//! Driving with others on a server of this network, or on one that this player opens for them.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::{fs, thread};

use anyhow::{Context, Error, Result, bail, ensure};
use gearbox_engine::Controls;
use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_gbx::inputs::TickInput;
use gearbox_lan::car::{Car, Reactor, Sighting};
use gearbox_lan::client::{Client, Event};
use gearbox_lan::dedicated::{self, Dedicated};
use gearbox_lan::follow::Follower;
use gearbox_lan::inputs::{Press, Tick};
use gearbox_lan::search;
use gearbox_lan::server::Server;
use gearbox_packs::install;
use gearbox_platform::own_server;
use gearbox_render::frame::Frame;
use glam::{Mat3, Mat4, Vec3};
use serde_json::Value;

use crate::best::{RESPAWN_ACTION, WHEEL_STEER};
use crate::race::Race;

pub use crate::rivals::{Found, Guests, News, Rank, Rival, Room};

pub const IS_POSSIBLE: bool = true;

/// How many ticks are told again each time, in case a message is lost.
const REPEATED: usize = 30;
/// Others are shown this long ago, so that there is nearly always a later place to move them to.
const SHOWN_AGO_MS: f64 = 100.0;
/// For how long a car goes straight on when nothing is heard of it.
const LONGEST_GUESS_MS: f32 = 100.0;
/// Who isn't heard of for this long has left.
const GONE_AFTER_MS: f64 = 3000.0;
const KEPT_SIGHTINGS: usize = 20;
/// A car that is further from its last place than this was put there.
const JUMP: f32 = 8.0;
/// How far apart our own time and the server's can be for the same line.
const SAME_LINE_MS: u32 = 60;
/// The game's servers count themselves as a player with this number.
const SERVER: u8 = 0;
/// What the player's own server answers if all is well.
const FOUND: u16 = 200;

/// The servers that a search finds.
pub struct Search(Receiver<Result<Vec<Found>>>);

impl Search {
    pub fn start(packs: &Path) -> Self {
        let (sender, found) = channel();
        let packs = packs.to_path_buf();
        thread::spawn(move || {
            let answer = |server: search::Found| {
                let (players, track) = server.game.unzip();
                Found { address: server.address.to_string(), name: server.name, players, track }
            };
            let found = search::search(&packs).map(|found| found.into_iter().map(answer).collect());
            // The page may be closed by now.
            let _ = sender.send(found);
        });
        Self(found)
    }

    /// What it found, once it is done.
    pub fn take(&self) -> Option<Result<Vec<Found>>> {
        self.0.try_recv().ok()
    }
}

#[derive(Default)]
struct Other {
    name: Option<String>,
    club_tag: String,
    zone: Option<String>,
    best_ms: Option<u32>,
    sightings: VecDeque<Sighting>,
    /// How often the car was put at the start, and what it passed since then.
    placed: Option<u8>,
    /// Since when, by the server's clock, or 0 if we came later.
    placed_at: u32,
    times: Vec<u32>,
    shown: Option<Frame>,
}

impl Other {
    /// Whether their car is on the track, by the server's clock.
    fn has_car(&self, now: f64) -> bool {
        self.sightings.back().is_some_and(|last| now - f64::from(last.time) <= GONE_AFTER_MS)
    }
}

/// Where the game's dedicated server belongs, if somebody wants to play with it.
fn dedicated_folder() -> PathBuf {
    install::data_dir().join("trackmania-server")
}

/// Tell what is missing before a track is chosen for these guests.
pub fn check_host(guests: Guests) -> Result<()> {
    if guests == Guests::Gearbox {
        return Ok(());
    }
    let folder = dedicated_folder();
    ensure!(
        dedicated::is_in(&folder),
        "Trackmania only joins its own dedicated server, which Nadeo offers for free. Unpack it into {}",
        folder.display()
    );
    Ok(())
}

/// Ask the player's own server for the way into one of its rooms. This waits for the answer.
pub fn ask_room(room: &str) -> Result<Room> {
    let answer = own_server::ask(&format!("/gearbox/rooms/{room}"), Some("")).map_err(Error::msg)?;
    let (FOUND, content) = answer else { bail!("{}", String::from_utf8_lossy(&answer.1)) };
    let way: Value = serde_json::from_slice(&content)?;
    let (Some(port), Some(ticket)) = (way["port"].as_u64(), way["ticket"].as_str()) else {
        bail!("the server answered something unknown")
    };
    let host = own_server::host().map_err(Error::msg)?;
    Ok(Room { address: format!("{host}:{port}"), ticket: ticket.into() })
}

/// A server of this player's.
enum Host {
    Own(Server),
    Game(Dedicated),
}

impl Host {
    fn play(&self, map: Vec<u8>) -> Result<()> {
        match self {
            Self::Own(server) => server.play(map),
            Self::Game(server) => server.play(&map)?,
        }
        Ok(())
    }

    fn error(&mut self) -> Option<String> {
        match self {
            Self::Own(server) => server.error(),
            Self::Game(server) => server.error(),
        }
    }
}

pub struct Online {
    client: Client,
    /// The server, if it is ours.
    server: Option<Host>,
    /// Where this player is at home, until the server was told.
    zone: Option<String>,
    is_watching: bool,
    me: u8,
    others: BTreeMap<u8, Other>,
    /// When the current race starts, by the server's clock.
    start: Option<u32>,
    starts_now: bool,
    follower: Follower,
    is_corrected: bool,
    /// In which tick of the race its driver gave up.
    restart_at: Option<usize>,
    wants_restart: bool,
}

impl Online {
    /// Join in the background.
    pub fn join(address: &str, name: &str, zone: String, packs: &Path) -> Result<Self> {
        let client = Client::join(address.to_string(), name.to_string(), packs.to_path_buf());
        Ok(Self { zone: Some(zone), ..Self::with(client, None) })
    }

    /// Come into a room in the background.
    pub fn join_room(room: Room, name: &str, packs: &Path) -> Result<Self> {
        let client = Client::join_room(room.address, name.to_string(), room.ticket, packs.to_path_buf());
        Ok(Self::with(client, None))
    }

    /// Open a server on this computer, and join it.
    pub fn host(map: &Path, name: &str, zone: String, packs: &Path, guests: Guests) -> Result<Self> {
        let map = fs::read(map).with_context(|| map.display().to_string())?;
        let (name, packs) = (name.to_string(), packs.to_path_buf());
        let here = |port: u16| format!("127.0.0.1:{port}");
        let (client, host) = match guests {
            Guests::Gearbox => {
                let server = Server::start(name.clone(), map, packs.clone())?;
                (Client::join(here(server.port), name, packs), Host::Own(server))
            }
            Guests::Trackmania => {
                let server = Dedicated::start(&dedicated_folder(), &name, &map)?;
                (Client::join_soon(here(server.port), name, packs), Host::Game(server))
            }
        };
        Ok(Self { zone: Some(zone), ..Self::with(client, Some(host)) })
    }

    fn with(client: Client, server: Option<Host>) -> Self {
        Self {
            client,
            server,
            zone: None,
            is_watching: false,
            me: 0,
            others: BTreeMap::new(),
            start: None,
            starts_now: false,
            follower: Follower::default(),
            is_corrected: false,
            restart_at: None,
            wants_restart: false,
        }
    }

    pub fn is_host(&self) -> bool {
        self.server.is_some()
    }

    /// Go on to another track with everybody.
    pub fn play(&self, map: &Path) -> Result<()> {
        let Some(server) = &self.server else { return Ok(()) };
        server.play(fs::read(map).with_context(|| map.display().to_string())?)
    }

    /// The track is ready to be driven on.
    pub fn loaded(&self) {
        self.client.loaded();
    }

    /// Hear what happened. The race is the one on the server's track, if that is loaded.
    pub fn listen(&mut self, mut race: Option<&mut Race>) -> Vec<News> {
        let mut news = Vec::new();
        for event in self.client.events() {
            match event {
                Event::Joined(number) => self.me = number,
                Event::Map(file) => news.push(match keep_map(&file) {
                    Ok(file) => {
                        self.start = None;
                        self.others.values_mut().for_each(|other| other.best_ms = None);
                        News::Map(file)
                    }
                    Err(error) => News::Closed(format!("{error:#}")),
                }),
                Event::Player(player) if player.number == SERVER => {}
                Event::Player(player) => {
                    self.others.entry(player.number).or_default().name = Some(player.name);
                }
                Event::ClubTag { player, tag } => self.others.entry(player).or_default().club_tag = tag,
                Event::Zone { player, zone } => self.others.entry(player).or_default().zone = Some(zone),
                Event::Chat { player, text } => {
                    let name = self.others.get(&player).and_then(|other| other.name.clone());
                    news.push(News::Chat { name: name.unwrap_or_default(), text });
                }
                Event::Start(start) => {
                    (self.start, self.starts_now) = (Some(start), true);
                    (self.is_corrected, self.wants_restart, self.restart_at) = (false, false, None);
                    self.follower.restart();
                }
                Event::Cars(cars) => cars.into_iter().for_each(|car| self.see(car, race.as_deref_mut())),
                Event::Passed(passed) => self.pass(passed.player, passed.time_ms, race.as_deref_mut()),
                Event::Standings(standings) => {
                    if let Some(zone) = self.zone.take() {
                        self.client.tell_zone(zone);
                    }
                    self.others.retain(|number, _| standings.iter().any(|known| known.player == *number));
                    for standing in standings {
                        self.others.entry(standing.player).or_default().best_ms = standing.best_ms;
                    }
                }
                Event::Closed(reason) => {
                    let own = self.server.as_mut().and_then(Host::error);
                    news.push(News::Closed(own.unwrap_or(reason)));
                }
            }
        }
        news
    }

    fn see(&mut self, sighting: Sighting, race: Option<&mut Race>) {
        if sighting.driver == self.me {
            let (Some(start), Some(race)) = (self.start.filter(|_| !self.starts_now), race) else { return };
            let race_ms = sighting.time.wrapping_sub(start) as i32;
            let before = self.follower.corrections();
            self.follower.correct(race.session_mut(), race_ms, &sighting.car);
            self.is_corrected |= self.follower.corrections() != before;
        }
        let other = self.others.entry(sighting.driver).or_default();
        if other.placed != Some(sighting.car.placed) {
            other.placed_at = if other.placed.is_some() { sighting.time } else { 0 };
            other.placed = Some(sighting.car.placed);
            other.times.clear();
        }
        if other.sightings.back().is_none_or(|last| last.time < sighting.time) {
            other.sightings.push_back(sighting);
        }
        if other.sightings.len() > KEPT_SIGHTINGS {
            other.sightings.pop_front();
        }
    }

    /// Take in a time that is told many times over. The game's own servers name no best times, so
    /// those are counted here.
    fn pass(&mut self, player: u8, time_ms: u32, race: Option<&mut Race>) {
        let Some(race) = race else { return };
        if player == self.me {
            race.set_official(time_ms, SAME_LINE_MS);
        }
        let Some(other) = self.others.get_mut(&player) else { return };
        // Among the bits of a message, some look like a time that never was.
        let has_driven = |seen: &Sighting| time_ms <= seen.time.wrapping_sub(other.placed_at) + SAME_LINE_MS;
        if !other.sightings.back().is_some_and(has_driven) {
            return;
        }
        // It can still be told after the car is back at the start.
        let is_new = other.times.last().is_none_or(|&last| time_ms > last);
        let is_of_this_race = other.sightings.back().is_some_and(|seen| !seen.car.waits);
        if !is_new || !is_of_this_race {
            return;
        }
        other.times.push(time_ms);
        if other.times.len() == race.lines_to_finish() && other.best_ms.is_none_or(|best| time_ms < best) {
            other.best_ms = Some(time_ms);
        }
    }

    /// Whether a race was announced since the last time.
    pub fn starts(&mut self) -> bool {
        std::mem::take(&mut self.starts_now)
    }

    /// Whether the server moved the car, so that its inputs alone don't repeat the run.
    pub fn is_corrected(&self) -> bool {
        self.is_corrected
    }

    /// Say something to everybody, who then hear it from the server, as this player does.
    pub fn say(&self, text: String) {
        self.client.say(text);
    }

    /// Take the own car off the track to watch the others, or let it drive again.
    pub fn watch(&mut self, is_watching: bool) {
        if self.is_watching != is_watching {
            self.is_watching = is_watching;
            self.client.watch(is_watching);
        }
    }

    pub fn restart(&mut self) {
        self.wants_restart = true;
    }

    /// Drive on to where the server is, with what the car was told and for how long each.
    pub fn drive(&mut self, race: &mut Race, held: &[(f32, Controls)]) {
        let (Some(start), Some(now)) = (self.start, self.client.now()) else { return };
        let race_ms = now - f64::from(start);
        let mut left: f64 = held.iter().map(|(seconds, _)| f64::from(*seconds) * 1000.0).sum();
        for &(seconds, controls) in held {
            left -= f64::from(seconds) * 1000.0;
            race.pursue(race_ms - left, controls, |session| self.follower.remember(session));
        }
        let run = race.inputs();
        let ticks = run.controls.len();
        if ticks == 0 {
            return;
        }
        if std::mem::take(&mut self.wants_restart) {
            self.restart_at = Some(ticks - 1);
        }
        let first = ticks.saturating_sub(REPEATED);
        let tick = |number: usize| {
            let controls = run.controls[number];
            let steer = (controls.steer * 127.0).round() as i8;
            let press = match self.restart_at {
                Some(at) if at == number => Press::Restart,
                _ if run.actions[number] & RESPAWN_ACTION != 0 => Press::Respawn,
                _ => Press::Nothing,
            };
            Tick { input: TickInput { steer, gas: controls.gas > 0.0, brake: controls.brake > 0.0 }, press }
        };
        let first_ms = race.race_ms() - (ticks - first) as i32 * 10;
        self.client.drive(start.wrapping_add_signed(first_ms), (first..ticks).map(tick).collect());
    }

    fn rank(&self, best_ms: Option<u32>) -> Option<usize> {
        let faster =
            |own: u32| self.others.values().filter_map(|other| other.best_ms).filter(move |&time| time < own);
        best_ms.map(|own| 1 + faster(own).count())
    }

    /// Everybody's best times, the fastest first.
    pub fn ranking(&self) -> Vec<Rank> {
        let named =
            self.others.iter().filter_map(|(number, other)| Some((number, other, other.name.clone()?)));
        let mut ranking: Vec<_> = named
            .map(|(&number, other, name)| Rank { name, best_ms: other.best_ms, is_me: number == self.me })
            .collect();
        ranking.sort_by_key(|rank| (rank.best_ms.is_none(), rank.best_ms));
        ranking
    }

    /// Everybody else, as the game's scripts want to know them.
    pub fn others(&self, race: &Race) -> Vec<gearbox_menus::Rival> {
        let race_length = race.lines_to_finish();
        let now = self.client.now();
        let others = self.others.iter().filter(|(number, _)| **number != self.me);
        let rival = |(&number, other): (&u8, &Other)| {
            Some(gearbox_menus::Rival {
                number,
                name: other.name.clone()?,
                club_tag: other.club_tag.clone(),
                zone: other.zone.clone().unwrap_or_else(|| "World".into()),
                has_car: now.is_some_and(|now| other.has_car(now)),
                best: other.best_ms.map(|time| time as i32),
                times: other.times.iter().map(|&time| time as i32).collect(),
                race_length,
            })
        };
        others.filter_map(rival).collect()
    }

    /// Everybody else's car as it is shown now. `own` tells what a car on this track is like.
    pub fn rivals(&mut self, own: &Frame) -> Vec<Rival> {
        let Some(now) = self.client.now() else { return Vec::new() };
        let places: BTreeMap<u8, usize> = self
            .others
            .iter()
            .map(|(&number, other)| (number, self.rank(other.best_ms).unwrap_or(0)))
            .collect();
        let me = self.me;
        let others = self.others.iter_mut().filter(|(number, _)| **number != me);
        others
            .filter_map(|(number, other)| {
                if !other.has_car(now) {
                    return None;
                }
                let mut frame = frame(&between(&other.sightings, now - SHOWN_AGO_MS)?, own);
                if let Some(last) = &other.shown {
                    frame.follow(last);
                }
                other.shown = Some(frame);
                Some(Rival {
                    number: *number,
                    name: other.name.clone().unwrap_or_default(),
                    rank: places[number],
                    frame,
                })
            })
            .collect()
    }
}

/// Keep a map from the server where the loader finds it.
fn keep_map(file: &[u8]) -> Result<PathBuf> {
    let folder = install::data_dir().join("network");
    fs::create_dir_all(&folder)?;
    let path = folder.join("Track.Map.Gbx");
    fs::write(&path, file).with_context(|| path.display().to_string())?;
    Ok(path)
}

/// Where a car was at a time of the server's clock.
fn between(sightings: &VecDeque<Sighting>, time: f64) -> Option<Car> {
    let after = sightings.iter().position(|sighting| f64::from(sighting.time) > time);
    let last = sightings.back()?;
    let Some(after) = after else {
        let ahead = ((time - f64::from(last.time)) as f32).min(LONGEST_GUESS_MS) / 1000.0;
        return Some(Car { position: last.car.position + last.car.velocity * ahead, ..last.car });
    };
    let next = &sightings[after];
    let Some(before) = after.checked_sub(1).map(|before| &sightings[before]) else { return Some(next.car) };
    if before.car.placed != next.car.placed || before.car.position.distance(next.car.position) > JUMP {
        return Some(before.car);
    }
    let share = (time - f64::from(before.time)) / f64::from(next.time - before.time);
    Some(mix(&before.car, &next.car, share as f32))
}

fn mix(from: &Car, to: &Car, share: f32) -> Car {
    let mut car = *from;
    car.position = from.position.lerp(to.position, share);
    car.rotation = from.rotation.slerp(to.rotation, share);
    car.velocity = from.velocity.lerp(to.velocity, share);
    car.rpm = from.rpm + (to.rpm - from.rpm) * share;
    car.steer = from.steer + (to.steer - from.steer) * share;
    for (wheel, next) in car.wheels.iter_mut().zip(&to.wheels) {
        wheel.travel += (next.travel - wheel.travel) * share;
        // The angle starts over after many turns.
        if (next.angle - wheel.angle).abs() < std::f32::consts::TAU {
            wheel.angle += (next.angle - wheel.angle) * share;
        }
    }
    car
}

/// How a car looks that the server told of. What it doesn't tell is as on a car at rest.
fn frame(car: &Car, own: &Frame) -> Frame {
    let mut frame = Frame::at_rest(own.model);
    frame.place(Mat4::from_rotation_translation(car.rotation, car.position));
    let [x, y, z, w] = car.rotation.to_array();
    frame.body[12..16].copy_from_slice(&[w, x, y, z]);
    frame.body[16..19].copy_from_slice(&car.velocity.to_array());
    frame.body[19..22].copy_from_slice(&car.spin.to_array());
    frame.controls = Controls { steer: car.steer, gas: car.gas, brake: car.brake };
    frame.brakes = car.brake > 0.0;
    (frame.rpm, frame.gear, frame.held) = (car.rpm, car.gear.into(), car.waits);
    let effects = match car.reactor {
        None => 0,
        Some(Reactor { is_strong: false, is_down: false }) => ActiveEffects::REACTOR_UP.0,
        Some(Reactor { is_strong: false, is_down: true }) => ActiveEffects::REACTOR_DOWN.0,
        Some(Reactor { is_strong: true, is_down: false }) => ActiveEffects::REACTOR_2_UP.0,
        Some(Reactor { is_strong: true, is_down: true }) => ActiveEffects::REACTOR_2_DOWN.0,
    };
    frame.effects = effects;
    let aside = (Mat3::from_quat(car.rotation) * Vec3::X).dot(car.velocity).abs();
    for (place, (wheel, told)) in frame.wheels.iter_mut().zip(&car.wheels).enumerate() {
        let known = &own.wheels[place];
        let [x, y, z] = known.position;
        wheel.position = [x, y - known.travel + told.travel, z];
        wheel.travel = told.travel;
        wheel.radius = known.radius;
        (wheel.spin, wheel.turns, wheel.contact) = (told.angle, told.spin, told.touches);
        (wheel.slip, wheel.slipping, wheel.scrape) = (told.slip, told.slip > 0.0, aside);
        (wheel.ice, wheel.dirt) = (told.ice, told.dirt);
        // The front wheels are the ones ahead of the middle.
        wheel.steer = if z > 0.0 { car.steer * WHEEL_STEER } else { 0.0 };
    }
    frame
}

/// Somebody else on our server, who only drives straight on.
#[cfg(test)]
pub struct Guest {
    client: Client,
    start: Option<u32>,
}

#[cfg(test)]
impl Guest {
    pub fn join(online: &Online, name: &str, packs: &Path) -> Self {
        let Some(Host::Own(server)) = &online.server else { panic!("the server isn't ours") };
        let address = format!("127.0.0.1:{}", server.port);
        Self { client: Client::join(address, name.into(), packs.into()), start: None }
    }

    pub fn drive(&mut self) {
        for event in self.client.events() {
            match event {
                Event::Map(_) => self.client.loaded(),
                Event::Start(start) => {
                    self.client.tell_zone("World|Europe|France".into());
                    self.client.say("$0f0Hello$g from the guest".into());
                    self.start = Some(start);
                }
                _ => {}
            }
        }
        let (Some(start), Some(now)) = (self.start, self.client.now()) else { return };
        let ticks = ((now - f64::from(start)) / 10.0).floor() as i32;
        let input = TickInput { steer: 0, gas: true, brake: false };
        let first = ticks - REPEATED as i32;
        let ticks = vec![Tick { input, press: Press::Nothing }; REPEATED];
        self.client.drive(start.wrapping_add_signed(first * 10), ticks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sighting(time: u32, x: f32, placed: u8) -> Sighting {
        let car = Car { position: Vec3::X * x, velocity: Vec3::X * 10.0, placed, ..Car::default() };
        Sighting { driver: 1, time, car }
    }

    #[test]
    fn cars_move_between_the_places_where_they_were_seen() {
        let seen = VecDeque::from([sighting(1000, 0.0, 1), sighting(1020, 1.0, 1), sighting(1040, 50.0, 2)]);
        let at = |time: f64| between(&seen, time).unwrap().position.x;
        assert_eq!(at(990.0), 0.0);
        assert_eq!(at(1010.0), 0.5);
        // It was put somewhere else, which is no way to drive along.
        assert_eq!(at(1030.0), 1.0);
        // For a moment it goes straight on.
        assert_eq!(at(1090.0), 50.5);
        assert_eq!(at(9000.0), 51.0);
    }
}
