//! The scene behind the home screen: the game's menu video, its podium room, the car and
//! the driver.

use gearbox_platform::thread;
use gearbox_platform::thread::JoinHandle;
use gearbox_platform::time::Instant;

use anyhow::{Result, anyhow};
use gearbox_packs::assets::Car;
use gearbox_packs::install::Game as Install;
use gearbox_packs::visual::{Fog, Mood, Stance, Texture};
use gearbox_packs::webm;
use gearbox_render::mesh::{DrawList, Instance, Mesh, MeshId, Pass, TextureId, Vertex};
use gearbox_render::models::{ContactShadow, VisualGpu, body_transform};
use gearbox_render::open_sky::OpenSky;
use gearbox_render::particles::{Particles, Sheets};
use gearbox_render::pilot::{PilotData, PilotGpu};
use gearbox_render::renderer::{COLOR, Gpu, Renderer, View, record};
use gearbox_render::visual::{self, VisualWorld};
use glam::{DVec3, Mat4, Vec3};

use crate::controls::Command;
use crate::hud::Hud;
use crate::menu_car::MenuCar;
use crate::settings::Settings;
use crate::theme::{self, Art};
use crate::video::Video;
use crate::wardrobe::Outfit;

// The game's own camera, driver and lamp.
const EYE: DVec3 = DVec3::new(1.021, 1.126, -6.816);
const DOWN_DEGREES: f32 = 0.35;
const VIEW_DEGREES: f32 = 35.5;
const DRIVER: Vec3 = Vec3::new(-0.78, 0.24, -1.7);
const DRIVER_TURN_DEGREES: f32 = 140.0;
const LAMP: [f32; 3] = [3.3, 2.65, 2.6];
/// What the bright video wall adds from all sides.
const ROOM_LIGHT: [f32; 3] = [0.9, 0.74, 0.71];
/// How much brighter the picture is than the light, in stops.
const ROOM_STOPS: f32 = 0.5;
const LAMP_HEIGHT_DEGREES: f32 = 60.0;
const LAMP_TURN_DEGREES: f32 = 182.0;

/// The middle of the platform in the game's picture of the room, and two of its edges at a right angle.
const PLATFORM: Vec3 = Vec3::new(0.016, 0.235, -0.097);
const PLATFORM_EDGES: [Vec3; 2] = [Vec3::new(-2.09, 0.0, -0.286), Vec3::new(-0.264, 0.0, 1.94)];
/// How far from its middle there are shadows.
const SHADOW_RADIUS: f32 = 3.5;
/// How much of the lamp's light the platform scatters.
const PLATFORM_COLOR: [f32; 4] = [0.115, 0.113, 0.112, 1.0];

/// Everything the scene reads from the disk.
struct Parts {
    /// The first picture of the video, and all of them.
    video: Result<(Texture, Vec<webm::Frame>)>,
    room: Result<Texture>,
    car: VisualWorld,
    driver: Result<PilotData>,
    mood: Result<Mood>,
    sheets: Sheets,
}

fn read(install: &Install, compressed: bool, outfit: &Outfit) -> Result<Parts> {
    let packs = install.open()?;
    let video = theme::menu_video(install, &packs);
    let mood = Mood::load(&packs, "Stadium", "Day")
        .map(|mood| lamplit(mood, video.as_ref().ok().map(|(picture, _)| picture)));
    Ok(Parts {
        video,
        room: theme::menu_room(&packs),
        mood,
        sheets: Sheets::read(&packs, "Stadium", compressed),
        driver: outfit.driver.load(install.open()?, Stance::Standing, compressed),
        car: visual::load_car(packs, Car::Sport, compressed, outfit.car.read(install)),
    })
}

fn start_loading(install: &Install, gpu: &Gpu, outfit: Outfit) -> JoinHandle<Result<Parts>> {
    let (install, compressed) = (install.clone(), gpu.bc);
    thread::spawn(move || read(&install, compressed, &outfit))
}

struct Scene {
    renderer: Renderer,
    car: VisualGpu,
    flames: Particles,
    driver: Option<PilotGpu>,
    shadow: ContactShadow,
    platform: MeshId,
    /// The picture of all, as large as the window, and what an eye under the platform sees.
    pictures: Option<[wgpu::Texture; 2]>,
    mirror: Option<TextureId>,
    opened: Instant,
}

pub struct Home {
    loading: Option<JoinHandle<Result<Parts>>>,
    scene: Option<Scene>,
    video: Option<Video>,
    car: MenuCar,
    outfit: Outfit,
}

impl Home {
    pub fn load(install: &Install, gpu: &Gpu, outfit: Outfit) -> Self {
        let loading = Some(start_loading(install, gpu, outfit.clone()));
        Self { loading, scene: None, video: None, car: MenuCar::new(), outfit }
    }

    /// Change what the car and the driver wear. The old ones stay until the new ones are ready.
    pub fn wear(&mut self, install: &Install, gpu: &Gpu, outfit: Outfit) {
        if self.outfit != outfit {
            self.loading = Some(start_loading(install, gpu, outfit.clone()));
            self.outfit = outfit;
        }
    }

    #[cfg(test)]
    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    fn finish_loading(&mut self, gpu: &Gpu, hud: &mut Hud) {
        let Some(loading) = self.loading.take_if(|loading| loading.is_finished()) else { return };
        let parts = loading.join().unwrap_or_else(|_| Err(anyhow!("the loader stopped unexpectedly")));
        match parts {
            Ok(mut parts) => {
                let frames = parts.video.as_mut().map(|(_, frames)| std::mem::take(frames));
                self.video = self.video.take().or_else(|| frames.ok().map(Video::start));
                self.scene = Some(Scene::new(gpu, hud, parts));
            }
            Err(error) => gearbox_platform::log!("home screen: {error:#}"),
        }
    }

    /// Move the video on that plays behind the home screen.
    pub fn play_video(&mut self, gpu: &Gpu, hud: &mut Hud, seconds: f32) {
        self.finish_loading(gpu, hud);
        if let Some(video) = &mut self.video {
            video.play(gpu, seconds, |texture| hud.add_picture(Art::MenuVideo, texture));
        }
    }

    /// Let the car answer a move through the menu.
    pub fn steer(&mut self, command: Command) {
        self.car.command(command);
    }

    /// Draw the car and the driver into their own picture, for [`crate::screens::home`] to show.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        hud: &mut Hud,
        encoder: &mut wgpu::CommandEncoder,
        settings: &Settings,
        seconds: f32,
    ) {
        self.car.advance(seconds);
        if let Some(scene) = &mut self.scene {
            scene.flames.update(self.car.frame(), &[], seconds);
            scene.renderer.set_quality(settings.quality());
            scene.draw(gpu, hud, encoder, &self.car);
        }
    }
}

impl Scene {
    fn new(gpu: &Gpu, hud: &mut Hud, parts: Parts) -> Self {
        for (art, picture) in
            [(Art::MenuVideo, parts.video.map(|(first, _)| first)), (Art::MenuRoom, parts.room)]
        {
            // The video goes on while the car changes.
            let shown = art == Art::MenuVideo && hud.has(art);
            if let Err(error) = picture.and_then(|p| if shown { Ok(()) } else { hud.add_art(art, &p) }) {
                gearbox_platform::log!("art {art:?}: {error:#}");
            }
        }
        let mut renderer = Renderer::new(gpu.clone(), [0; 3]);
        renderer.transparent = true;
        if let Err(error) =
            parts.mood.and_then(|mood| renderer.set_mood(&mood, &[], &[], &OpenSky::default(), None))
        {
            gearbox_platform::log!("home screen light: {error:#}");
        }
        let car = VisualGpu::upload(&mut renderer, &parts.car);
        let driver =
            parts.driver.inspect_err(|error| gearbox_platform::log!("home screen driver: {error:#}")).ok();
        let driver = driver.map(|driver| PilotGpu::upload(&mut renderer, driver));
        let shadow = ContactShadow::new(&mut renderer);
        let flames = Particles::new(&mut renderer, &parts.sheets);
        let platform = renderer.add_mesh(&disc());
        let opened = Instant::now();
        Self { renderer, car, flames, driver, shadow, platform, pictures: None, mirror: None, opened }
    }

    fn draw(&mut self, gpu: &Gpu, hud: &mut Hud, encoder: &mut wgpu::CommandEncoder, car: &MenuCar) {
        let size = hud.backdrop_size();
        let fits = |[picture, _]: &mut [wgpu::Texture; 2]| [picture.width(), picture.height()] == size;
        let pictures = self.pictures.take_if(fits).unwrap_or_else(|| {
            let pictures = [new_picture(gpu, size), new_picture(gpu, size)];
            hud.add_picture(Art::MenuCar, &pictures[0]);
            self.mirror = Some(self.renderer.add_picture(&pictures[1], self.mirror));
            pictures
        });
        // The renderer keeps the data of one view at a time, so the mirror is drawn before the rest.
        let mut first = gpu.device.create_command_encoder(&Default::default());
        self.draw_view(&pictures[1], &mut first, car, true);
        gpu.queue.submit([first.finish()]);
        self.draw_view(&pictures[0], encoder, car, false);
        self.pictures = Some(pictures);
    }

    /// The platform mirrors what an eye under it sees, upside down.
    fn draw_view(
        &mut self,
        picture: &wgpu::Texture,
        encoder: &mut wgpu::CommandEncoder,
        car: &MenuCar,
        is_mirror: bool,
    ) {
        let mut list = DrawList::default();
        let frame = car.frame();
        self.car.draw_car(&mut list, &self.shadow, body_transform(frame), Some(frame), None, 0.0);
        if let Some(driver) = &self.driver {
            let place =
                Mat4::from_translation(DRIVER) * Mat4::from_rotation_y(DRIVER_TURN_DEGREES.to_radians());
            driver.draw(&self.renderer, &mut list.instances, place, self.opened.elapsed().as_secs_f32());
        }
        let (mut eye, mut down_degrees) = (EYE, DOWN_DEGREES);
        if is_mirror {
            down_degrees = -DOWN_DEGREES;
            eye.y = 2.0 * f64::from(PLATFORM.y) - EYE.y;
        } else {
            list.instances.extend(self.mirror.map(|texture| Instance {
                mesh: self.platform,
                texture,
                transform: Mat4::from_translation(PLATFORM),
                tint: PLATFORM_COLOR,
                pass: Pass::Floor,
            }));
            self.flames.draw(&mut list, &self.car, frame, EYE.as_vec3());
        }
        list.shadows = self.renderer.light().map(|light| light.small_shadows(PLATFORM, SHADOW_RADIUS));
        let size = [picture.width(), picture.height()];
        let view = View { view_proj: camera(size, down_degrees), eye, fog: [100.0, 1000.0], realistic: true };
        let job = self.renderer.prepare(size, &view, &list, &picture.create_view(&Default::default()));
        record(encoder, &job, None);
    }
}

/// The top of the platform.
fn disc() -> Mesh {
    const CORNERS: u32 = 96;
    let place = |corner: u32| {
        let turn = std::f32::consts::TAU * corner as f32 / CORNERS as f32;
        PLATFORM_EDGES[0] * turn.cos() + PLATFORM_EDGES[1] * turn.sin()
    };
    let vertex = |place| Vertex::smooth(place, Vec3::Y, [255; 4], [0.0; 2]);
    Mesh {
        vertices: (0..CORNERS).map(place).map(vertex).collect(),
        indices: (1..CORNERS - 1).flat_map(|corner| [0, corner, corner + 1]).collect(),
    }
}

pub fn new_picture(gpu: &Gpu, size: [u32; 2]) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("home car"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn camera([width, height]: [u32; 2], down_degrees: f32) -> Mat4 {
    let ahead = Mat4::from_rotation_x(down_degrees.to_radians()).transform_vector3(Vec3::Z);
    let aspect = width as f32 / height as f32;
    glam::camera::rh::proj::directx::perspective_infinite_reverse(VIEW_DEGREES.to_radians(), aspect, 0.1)
        * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, ahead, Vec3::Y)
}

/// The lamp of the room, with the video all around it. The game reflects the video as well.
pub fn lamplit(mood: Mood, video: Option<&Texture>) -> Mood {
    let (height, turn) = (LAMP_HEIGHT_DEGREES.to_radians(), LAMP_TURN_DEGREES.to_radians());
    Mood {
        to_light: [height.cos() * turn.sin(), height.sin(), height.cos() * turn.cos()],
        light: LAMP,
        ambient: ROOM_LIGHT,
        clouds: None,
        stops: [ROOM_STOPS; 2],
        // The room is too small for haze.
        fog: Fog { density: 0.0, ..mood.fog },
        is_indoors: true,
        night: None,
        whole_sphere: mood.whole_sphere || video.is_some(),
        sky: video.cloned().unwrap_or(mood.sky),
        ..mood
    }
}
