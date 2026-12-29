//! The podium of a map after a match: the camera flies around it, with the best drivers beside their cars.

use gearbox_gbx::Map;
use gearbox_gbx::map::media::CameraFlight;
use gearbox_render::flight::Flight;
use gearbox_render::mesh::Instance;
use gearbox_render::pilot::{PilotData, PilotGpu};
use gearbox_render::race_camera::Shot;
use gearbox_render::renderer::Renderer;
use gearbox_world::statics::item_location;
use glam::{Mat3, Mat4, Vec3};

/// Where the game's podium has the cars of the first three, in its own space.
const CARS: [Vec3; 3] =
    [Vec3::new(0.0, 2.703, 0.0), Vec3::new(-4.206, 2.037, 0.0), Vec3::new(4.206, 1.6, 0.0)];
/// Where each driver stands, from the car.
const BESIDE_CAR: Vec3 = Vec3::new(1.0, 0.0, 0.5);
/// How far apart the drivers are in the same endless movement, so that they don't move as one.
const APART_SECONDS: f32 = 1.7;

/// Where the podium of a map stands, and how its author wants it shown.
pub struct Site {
    place: Option<Mat4>,
    flights: Vec<CameraFlight>,
}

impl Site {
    /// Nothing on maps with neither a podium nor a flight for it.
    pub fn find(map: &Map) -> Option<Self> {
        let is_podium = |model: &str| {
            let name = model.rsplit(['\\', '/']).next().unwrap_or(model).to_ascii_lowercase();
            name.strip_suffix(".item.gbx").unwrap_or(&name) == "podium"
        };
        let item = map.items.iter().find(|item| item.model.as_deref().is_some_and(is_podium));
        let place = item.map(|item| {
            let (rotation, position) = item_location(item);
            // The rotation comes row by row.
            Mat4::from_translation(position.into())
                * Mat4::from_mat3(Mat3::from_cols_array(&rotation).transpose())
        });
        let flights = map.podium.clone();
        (place.is_some() || Flight::has_free_camera(&flights)).then_some(Self { place, flights })
    }
}

pub struct Podium {
    place: Option<Mat4>,
    flight: Flight,
    drivers: Vec<PilotGpu>,
    /// How long it has been in view.
    pub seconds: f32,
}

impl Podium {
    pub fn new(site: Site, driver: Option<PilotData>, renderer: &mut Renderer) -> Self {
        let drivers = driver.map(|driver| {
            let first = PilotGpu::upload(renderer, driver);
            let others: Vec<_> = CARS[1..].iter().map(|_| first.another(renderer)).collect();
            std::iter::once(first).chain(others).collect()
        });
        Self {
            place: site.place,
            flight: Flight::around_podium(&site.flights, site.place.unwrap_or_default()),
            drivers: drivers.unwrap_or_default(),
            seconds: 0.0,
        }
    }

    pub fn advance(&mut self, seconds: f32) {
        self.seconds += seconds;
        self.flight.advance(seconds);
    }

    /// Show it from the start again after the next match.
    pub fn rewind(&mut self) {
        self.advance(-self.seconds);
    }

    pub fn shot(&self) -> Shot {
        self.flight.shot()
    }

    /// Where the cars of the best of so many players stand.
    pub fn car_places(&self, players: usize) -> Vec<Mat4> {
        let Some(place) = self.place else { return Vec::new() };
        CARS.into_iter().take(players).map(|car| place * Mat4::from_translation(car)).collect()
    }

    /// Queue the drivers of so many of the cars.
    pub fn draw_drivers(&self, renderer: &Renderer, instances: &mut Vec<Instance>, players: usize) {
        for (number, (driver, car)) in self.drivers.iter().zip(self.car_places(players)).enumerate() {
            let seconds = self.seconds + number as f32 * APART_SECONDS;
            driver.draw(renderer, instances, car * Mat4::from_translation(BESIDE_CAR), seconds);
        }
    }
}
