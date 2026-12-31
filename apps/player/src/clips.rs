//! The clips that authors put along their tracks with the MediaTracker. They start where the car gets to,
//! and show another view, recorded cars, and pictures over the race.
//!
//! Sounds, triangles in the world and effects on the picture are left out.

use std::collections::HashMap;

use gearbox_gbx::Map;
use gearbox_gbx::map::media::{Block, Clip, Condition, Move, Track as ClipTrack, Trigger};
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::Texture;
use gearbox_render::flight;
use gearbox_render::frame::Frame;
use gearbox_render::models::body_transform;
use gearbox_render::race_camera::{RaceCamera, Shot, Track};
use gearbox_render::visual::{TexData, tex_data};
use glam::{Mat4, Vec3};

use crate::best;
use crate::controls::{Action, ControlSettings, Device, Press};
use crate::hud::{Align, Color, Hud, Sprite, Style};
use crate::icons;
use crate::menu_painter::path_of;
use crate::theme::Face;

/// The size of a block, and the height of the lowest one.
const BLOCK: Vec3 = Vec3::new(32.0, 8.0, 32.0);
const LOWEST: f32 = -64.0;
/// Something at scale 1 has this part of the way from the middle to the edges of the screen as its size.
const UNIT: f32 = 0.5;
/// How large letters are compared with a picture of the same scale.
const LETTERS: f32 = 0.2;

#[derive(Default)]
pub struct Clips {
    all: Vec<(Clip, Trigger)>,
    cells_per_block: [i32; 3],
    pictures: HashMap<String, TexData>,
    /// Whether the car is where each of them starts, and how often each started in this run.
    is_inside: Vec<bool>,
    plays: Vec<u32>,
    playing: Option<Playing>,
    race_ms: i32,
    respawns: u32,
}

struct Playing {
    clip: usize,
    seconds: f32,
    /// The drives of every track that has some.
    cars: Vec<Vec<Drive>>,
    /// The player's camera behind one of these cars.
    chase: Option<(usize, RaceCamera)>,
}

struct Drive {
    from: f32,
    to: f32,
    starts: f32,
    run: Vec<Frame>,
}

impl Clips {
    pub fn read(map: &Map, packs: &PackSet, compressed: bool) -> Self {
        let all = map.clips.clone();
        let mut pictures = HashMap::new();
        for track in all.iter().flat_map(|(clip, _)| &clip.tracks) {
            for block in &track.blocks {
                let Block::Image { file, .. } = block else { continue };
                if pictures.contains_key(file) {
                    continue;
                }
                match read_picture(packs, file, compressed) {
                    Ok(picture) => _ = pictures.insert(file.clone(), picture),
                    Err(error) => gearbox_platform::log!("clip picture {file}: {error:#}"),
                }
            }
        }
        let count = all.len();
        Self {
            all,
            cells_per_block: map.cells_per_block,
            pictures,
            is_inside: vec![false; count],
            plays: vec![0; count],
            ..Self::default()
        }
    }

    /// Start and stop clips by where the car is now, and move the one that plays on.
    pub fn follow(
        &mut self,
        car: &Frame,
        respawns: u32,
        seconds: f32,
        camera: &RaceCamera,
        track: &dyn Track,
    ) {
        if self.all.is_empty() {
            return;
        }
        if car.race_ms < self.race_ms {
            self.playing = None;
            self.plays.fill(0);
            self.is_inside.fill(false);
        } else if respawns != self.respawns {
            self.playing.take_if(|playing| self.all[playing.clip].0.stops_at_respawn);
            self.is_inside.fill(false);
        }
        (self.race_ms, self.respawns) = (car.race_ms, respawns);
        if car.finish.is_some() {
            self.playing = None;
            return;
        }
        if let Some(playing) = &mut self.playing {
            playing.seconds += seconds;
        }
        self.trigger(car);
        self.playing.take_if(|playing| is_over(&self.all[playing.clip].0, playing.seconds));
        if let Some(playing) = &mut self.playing {
            playing.chase(&self.all[playing.clip].0, seconds, camera, track);
        }
    }

    fn trigger(&mut self, car: &Frame) {
        if car.race_ms < 0 {
            return;
        }
        let cell = self.cell(car.position().into());
        for number in 0..self.all.len() {
            let (clip, trigger) = &self.all[number];
            let is_here = trigger.cells.contains(&cell);
            if !is_here && clip.stops_outside {
                self.playing.take_if(|playing| playing.clip == number);
            }
            let is_inside = is_here && self.holds(trigger, number, car);
            let was_inside = std::mem::replace(&mut self.is_inside[number], is_inside);
            if is_inside && !was_inside {
                self.play(number, car);
            }
        }
    }

    pub fn play(&mut self, number: usize, car: &Frame) {
        self.plays[number] += 1;
        self.playing = Some(Playing::new(&self.all[number].0, number, car));
    }

    fn cell(&self, place: Vec3) -> [i32; 3] {
        let blocks = (place - Vec3::Y * LOWEST) / BLOCK;
        std::array::from_fn(|axis| (blocks[axis] * self.cells_per_block[axis] as f32).floor() as i32)
    }

    fn holds(&self, trigger: &Trigger, number: usize, car: &Frame) -> bool {
        let race_seconds = car.race_ms as f32 / 1000.0;
        let has_played = |value: f32| self.plays.get(value as usize).is_some_and(|&plays| plays > 0);
        // A run repeated with the same inputs gets the same clips.
        let chance = (car.race_ms % 100) as f32 / 100.0;
        // Chance decides only when the car arrives.
        let decided = self.is_inside[number];
        match trigger.condition {
            Condition::None => true,
            Condition::RaceTimeBelow => race_seconds < trigger.value,
            Condition::RaceTimeAbove => race_seconds > trigger.value,
            Condition::SpeedBelow => car.speed_kmh() < trigger.value,
            Condition::SpeedAbove => car.speed_kmh() > trigger.value,
            Condition::AlreadyTriggered => has_played(trigger.value),
            Condition::NotTriggeredYet => !has_played(trigger.value),
            Condition::MostPlays => decided || (self.plays[number] as f32) < trigger.value,
            Condition::RandomOnce => decided || (self.plays[number] == 0 && chance < trigger.value),
            Condition::Random => decided || chance < trigger.value,
        }
    }

    fn now(&self) -> Option<(&Clip, &Playing)> {
        self.playing.as_ref().map(|playing| (&self.all[playing.clip].0, playing))
    }

    /// The view that the clip has in place of the player's.
    pub fn shot(&self) -> Option<Shot> {
        let (clip, playing) = self.now()?;
        clip.tracks.iter().find_map(|track| {
            let (block, seconds) = shown(track, playing.seconds)?;
            match block {
                Block::Camera(take) => {
                    let base = match take.keys.first()?.anchor {
                        Some(anchor) => {
                            let place = body_transform(&playing.car(clip, anchor.car)?);
                            let still = Mat4::from_translation(place.w_axis.truncate());
                            if anchor.turns { place } else { still }
                        }
                        None => Mat4::IDENTITY,
                    };
                    Some(flight::shot_at(take, base, seconds))
                }
                Block::OwnCamera { car: Some(car), .. } => playing
                    .chase
                    .as_ref()
                    .filter(|(chased, _)| chased == car)
                    .map(|(_, camera)| *camera.shot()),
                _ => None,
            }
        })
    }

    /// The recorded cars that are on the track now.
    pub fn cars(&self) -> impl Iterator<Item = Frame> {
        self.now()
            .into_iter()
            .flat_map(|(clip, playing)| (1..=playing.cars.len()).filter_map(|car| playing.car(clip, car)))
    }

    /// Draw what lies flat on the screen.
    pub fn draw(&self, hud: &mut Hud, controls: &ControlSettings, device: Device) {
        let Some((clip, playing)) = self.now() else { return };
        let mut blocks: Vec<_> =
            clip.tracks.iter().filter_map(|track| shown(track, playing.seconds)).collect();
        let depth =
            |(block, seconds): &(&Block, f32)| moved(block, *seconds).map_or(0.0, |place| place.depth);
        blocks.sort_by(|a, b| depth(b).total_cmp(&depth(a)));
        for (block, seconds) in blocks {
            self.draw_block(hud, block, seconds, controls, device);
        }
        hud.fade_to(1.0);
    }

    fn draw_block(
        &self,
        hud: &mut Hud,
        block: &Block,
        seconds: f32,
        controls: &ControlSettings,
        device: Device,
    ) {
        let [right, top] = hud.edges();
        let place = moved(block, seconds).unwrap_or_default();
        // The left is positive in clips.
        let middle = [-place.place[0] * right, place.place[1] * top];
        let [width, height] = [place.scale[0] * UNIT * right, place.scale[1] * UNIT * top];
        hud.fade_to(place.opacity.clamp(0.0, 1.0));
        match block {
            Block::Image { file, .. } => {
                let Some(picture) = self.pictures.get(file) else { return };
                let (sine, cosine) = place.turn.sin_cos();
                let corners = [[-1.0, 1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]].map(|[x, y]| {
                    let (x, y) = (x * width / 2.0, y * height / 2.0);
                    [middle[0] + x * cosine - y * sine, middle[1] + x * sine + y * cosine]
                });
                let sprite = Sprite {
                    corners,
                    picture: Some(hud.named_texture(file, picture)),
                    source: [0.0, 0.0, 1.0, 1.0],
                    mask: None,
                    color: [255; 4],
                    is_recolored: false,
                    is_added: false,
                };
                hud.sprite(&sprite);
            }
            Block::Text { text, color, .. } => {
                let [red, green, blue] = *color;
                let style = Style::new(Face::Title, height * LETTERS, rgba([red, green, blue, 1.0]));
                let text = crate::formatted::plain(text);
                hud.turned_text(&text, middle, -place.turn.to_degrees(), style.align(Align::Center));
            }
            Block::Control { action, is_controller, .. } => {
                const GROUND: Color = [0, 5, 20, 180];
                let device = match (is_controller, device) {
                    (false, _) => Device::Keyboard,
                    (true, Device::Keyboard) => Device::PlayStation,
                    (true, device) => device,
                };
                if action == "Steer" {
                    return icons::draw_stick(hud, device, middle, height);
                }
                let Some(press) = press(action, controls, device) else { return };
                let left = middle[0] - icons::width(hud, press, device, height) / 2.0;
                icons::draw(hud, press, device, [left, middle[1]], height, GROUND);
            }
            Block::Fade { color: [red, green, blue], keys } => {
                hud.fade_to(1.0);
                let strength = between(keys, seconds, |key| key[0], |a, b, part| a[1] + (b[1] - a[1]) * part);
                let color = rgba([*red, *green, *blue, strength.unwrap_or_default()]);
                hud.rect([-right, 0.0, 2.0 * right, 2.0 * top], color);
            }
            Block::Triangles { is_flat: true, times, corners, colors, faces } => {
                hud.fade_to(1.0);
                let keys: Vec<_> = times.iter().zip(corners).collect();
                for face in faces {
                    let place = |corner: usize| {
                        let mix = |a: &(&f32, &Vec<[f32; 3]>), b: &(&f32, &Vec<[f32; 3]>), part: f32| {
                            Vec3::from(a.1[corner]).lerp(b.1[corner].into(), part)
                        };
                        let place = between(&keys, seconds, |key| *key.0, mix).unwrap_or_default();
                        [-place.x * right, place.y * top]
                    };
                    // One color for each, the mean of its corners.
                    let color = |corner: usize| colors.get(corner).copied().unwrap_or([1.0; 4]);
                    let [a, b, c] = face.map(color);
                    let color = std::array::from_fn(|i| (a[i] + b[i] + c[i]) / 3.0);
                    hud.triangle(face.map(place), rgba(color));
                }
            }
            _ => {}
        }
    }
}

impl Playing {
    fn new(clip: &Clip, number: usize, car: &Frame) -> Self {
        let drives = |track: &ClipTrack| -> Vec<Drive> {
            let blocks = track.blocks.iter();
            blocks
                .filter_map(|block| {
                    let Block::Drive { record, from, to, starts } = block else { return None };
                    let run = best::run_of(&record.entities, Frame::at_rest(car.model)).split_off(1);
                    Some(Drive { from: *from, to: *to, starts: *starts, run })
                })
                .collect()
        };
        let cars = clip.tracks.iter().map(drives).filter(|drives| !drives.is_empty()).collect();
        Self { clip: number, seconds: 0.0, cars, chase: None }
    }

    /// Where a recorded car is, counted from 1.
    fn car(&self, clip: &Clip, number: usize) -> Option<Frame> {
        let drives = self.cars.get(number.checked_sub(1)?)?;
        let drive = drives.iter().rfind(|drive| (drive.from..=drive.to).contains(&self.seconds))?;
        let times = best::times(&drive.run)?;
        let record_ms = (game_seconds(clip, self.seconds) - drive.starts) * 1000.0;
        best::frame_at(&drive.run, record_ms.clamp(times.start, times.end))
    }

    fn chase(&mut self, clip: &Clip, seconds: f32, camera: &RaceCamera, track: &dyn Track) {
        let chased = clip.tracks.iter().find_map(|track| match shown(track, self.seconds)?.0 {
            Block::OwnCamera { car, .. } => *car,
            _ => None,
        });
        let Some((number, frame)) = chased.and_then(|car| Some((car, self.car(clip, car)?))) else {
            self.chase = None;
            return;
        };
        match &mut self.chase {
            Some((chased, camera)) if *chased == number => camera.update(&frame, track, seconds),
            _ => self.chase = Some((number, camera.another(&frame))),
        }
    }
}

fn read_picture(packs: &PackSet, file: &str, compressed: bool) -> anyhow::Result<TexData> {
    let path = path_of(&format!("file://{file}"))?;
    tex_data(&Texture::decode(&path, packs.read_media(&path)?)?, compressed)
}

fn press(action: &str, controls: &ControlSettings, device: Device) -> Option<Press> {
    let action = match action {
        "Accelerate" => Action::Accelerate,
        "Brake" => Action::Brake,
        "SteerLeft" => Action::SteerLeft,
        "SteerRight" => Action::SteerRight,
        "GiveUp" => Action::GiveUp,
        "Respawn" => Action::Respawn,
        _ => return None,
    };
    match device {
        Device::Keyboard => controls.keys.of(action).first().map(|&key| Press::Key(key)),
        _ => controls.buttons.of(action).first().map(|&button| Press::Button(button)),
    }
}

/// From when until when something happens.
fn span(block: &Block) -> Option<[f32; 2]> {
    let ends = |times: &mut dyn DoubleEndedIterator<Item = f32>| {
        let first = times.next()?;
        Some([first, times.next_back().unwrap_or(first)])
    };
    match block {
        Block::Camera(take) => ends(&mut take.keys.iter().map(|key| key.time)),
        Block::OwnCamera { from, to, .. } | Block::Drive { from, to, .. } => Some([*from, *to]),
        Block::Image { moves, .. } | Block::Text { moves, .. } | Block::Control { moves, .. } => {
            ends(&mut moves.iter().map(|key| key.time))
        }
        Block::Fade { keys, .. } | Block::Time { keys } => ends(&mut keys.iter().map(|key| key[0])),
        Block::Triangles { times, .. } => ends(&mut times.iter().copied()),
    }
}

fn end(track: &ClipTrack) -> f32 {
    track.blocks.iter().filter_map(span).map(|[_, to]| to).fold(0.0, f32::max)
}

fn is_over(clip: &Clip, seconds: f32) -> bool {
    clip.tracks.iter().all(|track| !track.keeps_playing && !track.repeats && end(track) < seconds)
}

/// What a track shows, and at which of its seconds.
fn shown(track: &ClipTrack, seconds: f32) -> Option<(&Block, f32)> {
    let end = end(track);
    let seconds = match seconds > end {
        true if track.repeats && end > 0.0 => seconds % end,
        true if track.keeps_playing => end,
        _ => seconds,
    };
    let is_now = |block: &&Block| span(block).is_some_and(|[from, to]| (from..=to).contains(&seconds));
    track.blocks.iter().rfind(is_now).map(|block| (block, seconds))
}

/// The time of the game, which slow motion and pauses bend.
fn game_seconds(clip: &Clip, seconds: f32) -> f32 {
    let blocks = clip.tracks.iter().flat_map(|track| &track.blocks);
    let bends = blocks.filter_map(|block| match block {
        Block::Time { keys } if keys.first()?[0] <= seconds => Some(keys),
        _ => None,
    });
    let Some(keys) = bends.max_by(|a, b| a[0][0].total_cmp(&b[0][0])) else { return seconds };
    let past_end = (seconds - keys[keys.len() - 1][0]).max(0.0);
    let bent = between(keys, seconds, |key| key[0], |a, b, part| a[1] + (b[1] - a[1]) * part);
    bent.unwrap_or(seconds) + past_end
}

/// The value between two keys, or that of the first or last one outside of them.
fn between<K, V>(
    keys: &[K],
    seconds: f32,
    time: impl Fn(&K) -> f32,
    mix: impl Fn(&K, &K, f32) -> V,
) -> Option<V> {
    let next = keys.iter().position(|key| time(key) > seconds).unwrap_or(keys.len());
    let (before, after) = (keys.get(next.saturating_sub(1))?, keys.get(next).or(keys.last())?);
    let lasts = time(after) - time(before);
    let part = if lasts > 0.0 { ((seconds - time(before)) / lasts).clamp(0.0, 1.0) } else { 0.0 };
    Some(mix(before, after, part))
}

fn moved(block: &Block, seconds: f32) -> Option<Move> {
    let (Block::Image { moves, .. } | Block::Text { moves, .. } | Block::Control { moves, .. }) = block
    else {
        return None;
    };
    let mix = |a: f32, b: f32, part: f32| a + (b - a) * part;
    let pair = |a: [f32; 2], b: [f32; 2], part| [mix(a[0], b[0], part), mix(a[1], b[1], part)];
    between(
        moves,
        seconds,
        |key| key.time,
        |a, b, part| Move {
            time: seconds,
            place: pair(a.place, b.place, part),
            turn: mix(a.turn, b.turn, part),
            scale: pair(a.scale, b.scale, part),
            opacity: mix(a.opacity, b.opacity, part),
            depth: mix(a.depth, b.depth, part),
        },
    )
}

fn rgba(color: [f32; 4]) -> Color {
    color.map(|part| (part.clamp(0.0, 1.0) * 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gearbox_packs::assets::Car;

    fn clips(condition: Condition, value: f32) -> Clips {
        let fade = Block::Fade { color: [0.0; 3], keys: vec![[0.0, 0.0], [1.0, 1.0]] };
        let clip = Clip {
            tracks: vec![ClipTrack { blocks: vec![fade], ..Default::default() }],
            stops_at_respawn: true,
            ..Default::default()
        };
        let trigger = Trigger { condition, value, cells: vec![[3, 8, 0]] };
        Clips {
            all: vec![(clip, trigger)],
            cells_per_block: [3, 1, 3],
            is_inside: vec![false],
            plays: vec![0],
            ..Default::default()
        }
    }

    fn car(x: f32, race_ms: i32) -> Frame {
        let mut car = Frame::at_rest(Car::Sport);
        car.place(Mat4::from_translation(Vec3::new(x, 1.0, 1.0)));
        car.race_ms = race_ms;
        car
    }

    /// Whether the clip plays after each place and time of the car.
    fn plays(clips: &mut Clips, steps: &[(f32, i32)]) -> Vec<bool> {
        let follow = |&(x, race_ms): &(f32, i32)| {
            let car = car(x, race_ms);
            if car.race_ms < clips.race_ms {
                clips.playing = None;
                clips.is_inside.fill(false);
            }
            clips.race_ms = race_ms;
            clips.trigger(&car);
            clips.playing.is_some()
        };
        steps.iter().map(follow).collect()
    }

    #[test]
    fn a_clip_starts_in_its_cells() {
        let mut clips = clips(Condition::None, 0.0);
        assert_eq!(plays(&mut clips, &[(10.0, 0), (33.0, 100), (60.0, 200)]), [false, true, true]);
        assert_eq!(clips.plays, [1]);
    }

    #[test]
    fn a_clip_can_wait_for_the_clock() {
        let mut clips = clips(Condition::RaceTimeAbove, 2.0);
        assert_eq!(plays(&mut clips, &[(33.0, 100), (33.0, 1900), (33.0, 2100)]), [false, false, true]);
    }

    #[test]
    fn slow_motion_bends_the_time_of_the_game() {
        let block = Block::Time { keys: vec![[2.0, 2.0], [4.0, 3.0]] };
        let clip = Clip {
            tracks: vec![ClipTrack { blocks: vec![block], ..Default::default() }],
            ..Default::default()
        };
        assert_eq!([1.0, 3.0, 5.0].map(|seconds| game_seconds(&clip, seconds)), [1.0, 2.5, 4.0]);
    }

    #[test]
    fn a_track_can_hold_its_last_picture() {
        let blocks = vec![Block::OwnCamera { from: 1.0, to: 2.0, car: None }];
        let mut track = ClipTrack { blocks, ..Default::default() };
        assert!(shown(&track, 3.0).is_none());
        track.keeps_playing = true;
        assert_eq!(shown(&track, 3.0).map(|(_, seconds)| seconds), Some(2.0));
        assert!(shown(&track, 0.5).is_none());
    }
}
