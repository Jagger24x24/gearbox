//! The garage's turning car, or the driver, over a floor that reflects them.

use gearbox_platform::thread;
use gearbox_platform::thread::JoinHandle;

use anyhow::{Result, anyhow};
use gearbox_packs::assets::Car;
use gearbox_packs::install::Game as Install;
use gearbox_packs::visual::{Mood, Stance};
use gearbox_render::frame::Frame;
use gearbox_render::mesh::DrawList;
use gearbox_render::models::{ContactShadow, VisualGpu, body_transform};
use gearbox_render::open_sky::OpenSky;
use gearbox_render::pilot::{DriverLook, PilotData, PilotGpu};
use gearbox_render::renderer::{Gpu, Renderer, View, record};
use gearbox_render::visual::{self, VisualWorld};
use glam::{DVec3, Mat4, Vec3};

use crate::home::{lamplit, new_picture};
use crate::hud::Hud;
use crate::settings::Settings;
use crate::theme::Art;
use crate::wardrobe::CarSource;

// The game's own camera.
const EYE: DVec3 = DVec3::new(0.0, 2.3, -10.0);
const DOWN_DEGREES: f32 = 9.0;
const CAR_VIEW_DEGREES: f32 = 30.0;
const DRIVER_VIEW_DEGREES: f32 = 20.0;

const TURN_DEGREES: f32 = 147.0;
const DRIVER_TURN_DEGREES: f32 = 180.0;
const DEGREES_PER_SECOND: f32 = 20.0;
/// How long a choice stays before it is loaded, so that passing by one costs nothing.
const PAUSE: f32 = 0.15;

#[derive(Clone, Debug, PartialEq)]
pub enum Exhibit {
    Car(CarSource),
    Driver(DriverLook),
}

impl Exhibit {
    fn view_degrees(&self) -> f32 {
        match self {
            Self::Car(_) => CAR_VIEW_DEGREES,
            Self::Driver(_) => DRIVER_VIEW_DEGREES,
        }
    }
}

enum Model<Car, Driver> {
    Car(Car),
    Driver(Driver),
}

struct Parts {
    mood: Result<Mood>,
    model: Model<VisualWorld, PilotData>,
}

fn read(install: &Install, exhibit: &Exhibit, compressed: bool) -> Result<Parts> {
    let packs = install.open()?;
    let mood = Mood::load(&packs, "Stadium", "Day").map(|mood| lamplit(mood, None));
    let model = match exhibit {
        Exhibit::Car(source) => {
            Model::Car(visual::load_car(packs, Car::Sport, compressed, source.read(install)))
        }
        Exhibit::Driver(look) => Model::Driver(look.load(packs, Stance::Standing, compressed)?),
    };
    Ok(Parts { mood, model })
}

struct Stage {
    exhibit: Exhibit,
    renderer: Renderer,
    model: Model<(VisualGpu, ContactShadow), PilotGpu>,
}

#[derive(Default)]
pub struct Showroom {
    wanted: Option<Exhibit>,
    /// How long it has been wanted.
    waited: f32,
    loading: Option<(Exhibit, JoinHandle<Result<Parts>>)>,
    /// What can't be shown, so that it isn't tried again and again.
    broken: Option<Exhibit>,
    stage: Option<Stage>,
    /// The model, and how the floor reflects it.
    pictures: Option<[wgpu::Texture; 2]>,
    seconds: f32,
}

impl Showroom {
    pub fn show(&mut self, exhibit: Exhibit) {
        if self.wanted.as_ref() != Some(&exhibit) {
            (self.wanted, self.waited) = (Some(exhibit), 0.0);
        }
    }

    /// Whether another model is on its way.
    pub fn is_loading(&self) -> bool {
        self.wanted != self.stage.as_ref().map(|stage| stage.exhibit.clone()) && self.wanted != self.broken
    }

    /// Whether there is a model of the kind that is wanted now.
    pub fn is_ready(&self) -> bool {
        let kind = std::mem::discriminant::<Exhibit>;
        match (&self.wanted, &self.stage) {
            (Some(wanted), Some(stage)) => self.pictures.is_some() && kind(wanted) == kind(&stage.exhibit),
            _ => false,
        }
    }

    fn follow(&mut self, install: &Install, gpu: &Gpu) {
        if let Some((exhibit, thread)) = self.loading.take_if(|(_, thread)| thread.is_finished()) {
            match thread.join().unwrap_or_else(|_| Err(anyhow!("the loader stopped unexpectedly"))) {
                Ok(parts) => self.stage = Some(Stage::new(gpu, exhibit, parts)),
                Err(error) => {
                    gearbox_platform::log!("garage: {error:#}");
                    self.broken = Some(exhibit);
                }
            }
        }
        if self.loading.is_none() && self.waited >= PAUSE && self.is_loading() {
            let Some(exhibit) = self.wanted.clone() else { return };
            let (install, compressed, read_exhibit) = (install.clone(), gpu.bc, exhibit.clone());
            let thread = thread::spawn(move || read(&install, &read_exhibit, compressed));
            self.loading = Some((exhibit, thread));
        }
    }

    /// Draw the model into the pictures that the garage's page shows.
    pub fn draw(&mut self, install: &Install, gpu: &Gpu, hud: &mut Hud, settings: &Settings, seconds: f32) {
        self.waited += seconds;
        self.seconds += seconds;
        self.follow(install, gpu);
        let Some(stage) = &mut self.stage else { return };
        stage.renderer.set_quality(settings.quality());
        let size = hud.backdrop_size();
        let fits = |[picture, _]: &mut [wgpu::Texture; 2]| [picture.width(), picture.height()] == size;
        let pictures = self.pictures.take_if(fits).unwrap_or_else(|| {
            let pictures = [new_picture(gpu, size), new_picture(gpu, size)];
            hud.add_picture(Art::Showroom, &pictures[0]);
            hud.add_picture(Art::ShowroomFloor, &pictures[1]);
            pictures
        });
        for (picture, is_reflected) in pictures.iter().zip([false, true]) {
            // The renderer keeps the data of one view at a time, so each is drawn before the next.
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            stage.draw(picture, &mut encoder, self.seconds, is_reflected);
            gpu.queue.submit([encoder.finish()]);
        }
        self.pictures = Some(pictures);
    }
}

impl Stage {
    fn new(gpu: &Gpu, exhibit: Exhibit, parts: Parts) -> Self {
        let mut renderer = Renderer::new(gpu.clone(), [0; 3]);
        renderer.transparent = true;
        if let Err(error) =
            parts.mood.and_then(|mood| renderer.set_mood(&mood, &[], &[], &OpenSky::default(), None))
        {
            gearbox_platform::log!("garage light: {error:#}");
        }
        let model = match parts.model {
            Model::Car(car) => {
                Model::Car((VisualGpu::upload(&mut renderer, &car), ContactShadow::new(&mut renderer)))
            }
            Model::Driver(driver) => Model::Driver(PilotGpu::upload(&mut renderer, driver)),
        };
        Self { exhibit, renderer, model }
    }

    /// A reflection is what an eye under the floor sees, upside down.
    fn draw(
        &mut self,
        picture: &wgpu::Texture,
        encoder: &mut wgpu::CommandEncoder,
        seconds: f32,
        is_reflected: bool,
    ) {
        let mut list = DrawList::default();
        let turned = Mat4::from_rotation_y((TURN_DEGREES + seconds * DEGREES_PER_SECOND).to_radians());
        match &self.model {
            Model::Car((car, shadow)) => {
                let mut frame = Frame::at_rest(Car::Sport);
                frame.place(turned);
                frame.wheels.iter_mut().for_each(|wheel| wheel.contact = true);
                if !is_reflected {
                    car.shade_ground(&mut list, shadow, turned, frame.model, 1.0, |_| 1.0);
                }
                car.draw_car(&mut list, shadow, body_transform(&frame), Some(&frame), None, 0.0);
            }
            Model::Driver(driver) => {
                let place = Mat4::from_rotation_y(DRIVER_TURN_DEGREES.to_radians());
                driver.draw(&self.renderer, &mut list.instances, place, seconds);
            }
        }
        let size = [picture.width(), picture.height()];
        let side = if is_reflected { -1.0 } else { 1.0 };
        let eye = EYE * DVec3::new(1.0, f64::from(side), 1.0);
        let view = View {
            view_proj: camera(size, self.exhibit.view_degrees(), DOWN_DEGREES * side),
            eye,
            fog: [100.0, 1000.0],
            realistic: true,
        };
        let job = self.renderer.prepare(size, &view, &list, &picture.create_view(&Default::default()));
        record(encoder, &job, None);
    }
}

fn camera([width, height]: [u32; 2], view_degrees: f32, down_degrees: f32) -> Mat4 {
    let ahead = Mat4::from_rotation_x(down_degrees.to_radians()).transform_vector3(Vec3::Z);
    let aspect = width as f32 / height as f32;
    glam::camera::rh::proj::directx::perspective_infinite_reverse(view_degrees.to_radians(), aspect, 0.1)
        * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, ahead, Vec3::Y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_mirrors_what_stands_on_it() {
        let seen = |point: Vec3, side: f32| {
            let eye = EYE.as_vec3() * Vec3::new(1.0, side, 1.0);
            camera([1600, 900], CAR_VIEW_DEGREES, DOWN_DEGREES * side).project_point3(point - eye)
        };
        let point = Vec3::new(1.2, 0.8, -0.5);
        let (reflection, below) = (seen(point, -1.0), seen(point * Vec3::new(1.0, -1.0, 1.0), 1.0));
        assert!((reflection.x - below.x).abs() < 1e-5 && (reflection.y + below.y).abs() < 1e-5);
        // The camera looks down on the floor.
        assert!(seen(Vec3::ZERO, 1.0).y.abs() < 0.4);
    }
}
