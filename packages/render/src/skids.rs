//! The marks that tires leave: rubber when they slip, and tracks in soft ground. Ice, snow and plastic
//! stay clean.

use std::collections::VecDeque;

use gearbox_engine::surface;
use gearbox_packs::packs::PackSet;
use glam::{Mat4, Vec3};

use crate::frame::{Frame, Wheel};
use crate::mesh::{DrawList, Instance, Mesh, MeshId, Pass, TextureId, Vertex};
use crate::models::body_transform;
use crate::particles::car_picture;
use crate::renderer::Renderer;
use crate::visual::{TexData, tex_data};

/// A wheel that moves further at once was put there by a respawn.
const LONGEST_PIECE: f32 = 4.0;
/// The oldest marks of each kind go first, and fade on their way out.
const MOST_PIECES: usize = 4 * 800;
const FADING_PIECES: usize = 400;
/// Just above the ground.
const RISE: f32 = 0.015;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Track {
    Asphalt,
    Dirt,
    Sand,
    Grass,
}

impl Track {
    const ALL: [Self; 4] = [Self::Asphalt, Self::Dirt, Self::Sand, Self::Grass];

    fn file(self) -> &'static str {
        match self {
            Self::Asphalt => "AsphaltMarks",
            Self::Dirt => "DirtMarks",
            Self::Sand => "SandMarks",
            Self::Grass => "GrassMarks",
        }
    }

    fn width(self) -> f32 {
        match self {
            Self::Asphalt => 0.4,
            Self::Dirt => 1.0,
            Self::Sand | Self::Grass => 0.5,
        }
    }

    fn piece_length(self) -> f32 {
        if self == Self::Grass { 0.8 } else { 1.0 }
    }

    /// How many pieces show the picture once.
    fn pieces(self) -> usize {
        match self {
            Self::Asphalt | Self::Sand => 1,
            Self::Dirt => 10,
            Self::Grass => 8,
        }
    }

    /// The seconds that its marks stay for.
    fn lasts(self) -> f32 {
        if self == Self::Grass { 30.0 } else { f32::INFINITY }
    }

    fn strength(self, wheel: &Wheel) -> f32 {
        match self {
            Self::Asphalt => wheel.slip.clamp(0.0, 1.0),
            Self::Dirt | Self::Sand => 1.0,
            Self::Grass => 0.8,
        }
    }

    /// What a wheel leaves behind.
    fn of(wheel: &Wheel) -> Option<Self> {
        if !wheel.contact {
            return None;
        }
        match wheel.material {
            surface::DIRT | surface::DIRT_ROAD | surface::GRAVEL => Some(Self::Dirt),
            surface::SAND => Some(Self::Sand),
            // The packs have marks for snow and ice, but the game leaves none there.
            surface::SNOW | surface::ICE | surface::ROAD_ICE | surface::PLASTIC => None,
            surface::GRASS | surface::GREEN | surface::WET_GRASS => Some(Self::Grass),
            surface::WATER | surface::WET_ASPHALT | surface::WET_PAVEMENT => None,
            _ => wheel.slipping.then_some(Self::Asphalt),
        }
    }
}

/// The pictures, read but not on the GPU yet.
pub struct Tracks(Vec<(Track, TexData)>);

impl Tracks {
    /// Read what there is. Without a picture, its marks aren't drawn.
    pub fn read(packs: &PackSet, region: &str, bc: bool) -> Self {
        let read = |track: Track| -> anyhow::Result<(Track, TexData)> {
            Ok((track, tex_data(&car_picture(packs, region, track.file())?, bc)?))
        };
        let report = |track| {
            read(track).inspect_err(|error| gearbox_platform::log!("{track:?} marks: {error:#}")).ok()
        };
        Self(Track::ALL.into_iter().filter_map(report).collect())
    }
}

/// The start of the piece that a wheel lays now.
#[derive(Clone, Copy)]
struct Start {
    at: Vec3,
    track: Track,
    /// The pieces that the wheel laid before this one.
    laid: usize,
}

/// The ends of a line of marks fade.
#[derive(Clone, Copy)]
enum Part {
    First,
    Middle,
    Last,
}

#[derive(Clone, Copy)]
struct Mark {
    piece: Instance,
    laid_at: f32,
}

/// The marks of one car.
#[derive(Clone)]
pub struct Skids {
    /// The pieces of each track, for each part of a line.
    pieces: [[Vec<MeshId>; 3]; 4],
    textures: Vec<(Track, TextureId)>,
    /// The pictures that the user chose instead.
    replaced: Vec<(Track, TextureId)>,
    marks: [VecDeque<Mark>; 4],
    starts: [Option<Start>; 4],
    /// What each wheel has laid of its next piece.
    growing: [Option<Instance>; 4],
    clock: f32,
}

impl Skids {
    pub fn new(renderer: &mut Renderer, tracks: &Tracks) -> Self {
        let pieces = Track::ALL.map(|track| {
            [Part::First, Part::Middle, Part::Last].map(|part| {
                let count = track.pieces();
                (0..count).map(|piece| renderer.add_mesh(&strip(piece, count, part))).collect()
            })
        });
        let upload = |(track, picture): &(Track, TexData)| {
            let mips: Vec<&[u8]> = picture.mips.iter().map(Vec::as_slice).collect();
            let size = [picture.width, picture.height];
            (*track, renderer.add_texture_layers(picture.format, size, picture.layers, &mips))
        };
        Self::with(pieces, tracks.0.iter().map(upload).collect())
    }

    fn with(pieces: [[Vec<MeshId>; 3]; 4], textures: Vec<(Track, TextureId)>) -> Self {
        Self {
            pieces,
            textures,
            replaced: Vec::new(),
            marks: Default::default(),
            starts: [None; 4],
            growing: [None; 4],
            clock: 0.0,
        }
    }

    /// Draw the next marks with other pictures, as they are.
    pub(crate) fn replace(&mut self, pictures: Vec<(Track, TextureId)>) {
        self.replaced = pictures;
    }

    pub fn clear(&mut self) {
        self.marks.iter_mut().for_each(VecDeque::clear);
        self.starts = [None; 4];
        self.growing = [None; 4];
    }

    /// Lay marks from where the wheels were to where they are.
    pub fn update(&mut self, frame: &Frame, seconds: f32) {
        /// Rubber doesn't stick to a wetter road.
        const WET: f32 = 0.5;
        self.clock += seconds;
        for track in Track::ALL {
            let is_old = |mark: &mut Mark| self.clock - mark.laid_at > track.lasts();
            while self.marks[track as usize].pop_front_if(is_old).is_some() {}
        }
        let body = body_transform(frame);
        let up = Vec3::from(frame.axis(1));
        for (index, wheel) in frame.wheels.iter().enumerate() {
            let at = body.transform_point3(wheel.position.into()) - up * (wheel.radius - RISE);
            // Pointing down, the wheels carry the car on their reactors and not on their tires.
            let track = Track::of(wheel)
                .filter(|_| !frame.reactor_is_up())
                .filter(|track| *track != Track::Asphalt || frame.wetness <= WET);
            let goes_on = |start: &Start| Some(start.track) == track && start.at.distance(at) < LONGEST_PIECE;
            let Some(start) = self.starts[index].filter(goes_on) else {
                // What it laid so far ends the line.
                if let (Some(start), Some(last)) = (self.starts[index], self.growing[index].take()) {
                    self.keep(start.track, last);
                }
                self.starts[index] = track.map(|track| Start { at, track, laid: 0 });
                continue;
            };
            let strength = start.track.strength(wheel);
            if start.at.distance(at) < start.track.piece_length() {
                self.growing[index] = self.piece(start, at, up, strength, Part::Last);
                continue;
            }
            let part = if start.laid == 0 { Part::First } else { Part::Middle };
            if let Some(piece) = self.piece(start, at, up, strength, part) {
                self.keep(start.track, piece);
            }
            self.growing[index] = None;
            self.starts[index] = Some(Start { at, laid: start.laid + 1, ..start });
        }
    }

    fn keep(&mut self, track: Track, piece: Instance) {
        let marks = &mut self.marks[track as usize];
        if marks.len() == MOST_PIECES {
            marks.pop_front();
        }
        marks.push_back(Mark { piece, laid_at: self.clock });
    }

    fn piece(&self, start: Start, to: Vec3, up: Vec3, strength: f32, part: Part) -> Option<Instance> {
        let mut textures = self.replaced.iter().chain(&self.textures);
        let &(_, texture) = textures.find(|(track, _)| *track == start.track)?;
        let ahead = to - start.at;
        let aside = up.cross(ahead).normalize_or_zero() * start.track.width();
        Some(Instance {
            mesh: self.pieces[start.track as usize][part as usize][start.laid % start.track.pieces()],
            texture,
            transform: Mat4::from_cols(
                aside.extend(0.0),
                up.extend(0.0),
                ahead.extend(0.0),
                start.at.extend(1.0),
            ),
            tint: [1.0, 1.0, 1.0, strength],
            pass: Pass::Decal,
        })
    }

    pub fn draw(&self, list: &mut DrawList) {
        for marks in &self.marks {
            // Only the last ones before the limit fade.
            let room = MOST_PIECES - marks.len();
            list.instances.extend(marks.iter().enumerate().map(|(age, mark)| {
                let left = ((age + room) as f32 / FADING_PIECES as f32).min(1.0);
                let [red, green, blue, strength] = mark.piece.tint;
                Instance { tint: [red, green, blue, strength * left], ..mark.piece }
            }));
        }
        list.instances.extend(self.growing.iter().flatten());
    }
}

/// A piece of a picture on the ground, one unit wide and long, from its origin ahead.
fn strip(piece: usize, count: usize, part: Part) -> Mesh {
    let [starts, ends] = match part {
        Part::First => [0, 255],
        Part::Middle => [255, 255],
        Part::Last => [255, 0],
    };
    let corner = |x: f32, z: f32| {
        let along = (piece as f32 + z) / count as f32;
        let opacity = if z > 0.0 { ends } else { starts };
        Vertex::smooth(Vec3::new(x - 0.5, 0.0, z), Vec3::Y, [255, 255, 255, opacity], [x, along])
    };
    Mesh {
        vertices: vec![corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)],
        indices: vec![0, 1, 2, 0, 2, 3],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gearbox_engine::vehicle::effects::ActiveEffects;

    const TICK: f32 = 0.01;

    fn skids() -> Skids {
        let pieces = Track::ALL.map(|track| std::array::from_fn(|_| vec![MeshId(0); track.pieces()]));
        Skids::with(pieces, Track::ALL.map(|track| (track, TextureId(track as u32))).to_vec())
    }

    fn laid(skids: &Skids, track: Track) -> &VecDeque<Mark> {
        &skids.marks[track as usize]
    }

    fn car(at: f32, slipping: bool) -> Frame {
        let mut frame = crate::frame::still();
        frame.place(Mat4::from_translation(Vec3::Z * at));
        for wheel in &mut frame.wheels {
            (wheel.contact, wheel.slipping, wheel.material) = (true, slipping, surface::ASPHALT);
            wheel.slip = f32::from(slipping);
        }
        frame
    }

    #[test]
    fn only_slipping_tires_mark_asphalt_and_a_respawn_draws_no_line() {
        let mut skids = skids();
        skids.update(&car(0.0, false), TICK);
        skids.update(&car(1.0, false), TICK);
        assert!(laid(&skids, Track::Asphalt).is_empty());
        skids.update(&car(2.0, true), TICK);
        skids.update(&car(3.0, true), TICK);
        assert_eq!(laid(&skids, Track::Asphalt).len(), 4);
        let mark = laid(&skids, Track::Asphalt)[0].piece.transform;
        assert!((mark.transform_point3(Vec3::Z).z - 3.0).abs() < 1e-5);
        skids.update(&car(90.0, true), TICK);
        assert_eq!(laid(&skids, Track::Asphalt).len(), 4);
    }

    #[test]
    fn a_chosen_picture_takes_the_place_of_the_games() {
        let mut skids = skids();
        skids.replace(vec![(Track::Asphalt, TextureId(99))]);
        (0..2).for_each(|at| skids.update(&car(at as f32, true), TICK));
        let piece = laid(&skids, Track::Asphalt)[0].piece;
        assert_eq!((piece.texture, piece.tint[3]), (TextureId(99), 1.0));
    }

    #[test]
    fn ice_snow_and_plastic_stay_clean() {
        for material in [surface::ICE, surface::ROAD_ICE, surface::SNOW, surface::PLASTIC] {
            let mut skids = skids();
            for at in 0..3 {
                let mut frame = car(at as f32, true);
                frame.wheels.iter_mut().for_each(|wheel| wheel.material = material);
                skids.update(&frame, TICK);
            }
            assert!(skids.marks.iter().all(VecDeque::is_empty), "surface {material}");
        }
    }

    #[test]
    fn reactors_that_point_down_leave_no_marks() {
        for (effect, marks) in [(ActiveEffects::REACTOR_2_UP, 0), (ActiveEffects::REACTOR_2_DOWN, 4)] {
            let mut skids = skids();
            for at in 0..2 {
                skids.update(&Frame { effects: effect.0, ..car(at as f32, true) }, TICK);
            }
            assert_eq!(laid(&skids, Track::Asphalt).len(), marks);
        }
    }

    #[test]
    fn soft_ground_keeps_the_tracks_of_every_wheel() {
        let mut skids = skids();
        for at in 0..3 {
            let mut frame = car(at as f32, false);
            frame.wheels.iter_mut().for_each(|wheel| wheel.material = surface::DIRT);
            skids.update(&frame, TICK);
        }
        assert_eq!(laid(&skids, Track::Dirt).len(), 8);
    }

    #[test]
    fn grass_keeps_its_tracks_for_half_a_minute() {
        let on_grass = |at| {
            let mut frame = car(at, false);
            frame.wheels.iter_mut().for_each(|wheel| wheel.material = surface::GRASS);
            frame
        };
        let mut skids = skids();
        skids.update(&on_grass(0.0), TICK);
        skids.update(&on_grass(1.0), TICK);
        assert_eq!(laid(&skids, Track::Grass).len(), 4);
        skids.update(&on_grass(1.0), 31.0);
        assert!(laid(&skids, Track::Grass).is_empty());
    }
}
