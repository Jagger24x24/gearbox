//! A race by the game's own rules: its scripts say when a car starts and which ghosts drive along, and
//! show everything that is over the picture. The driving itself is in [`World`].

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gearbox_engine::Controls;
use gearbox_gbx::map::AuthorClone;
use gearbox_menus::{
    self as menus, Change, Crossing, Driver, Laps, Menus, Motion, Order, Run, Server, Source, Special, Track,
    Wish,
};
use gearbox_packs::install::Game as Install;
use gearbox_platform::internet;
use gearbox_platform::time::{Duration, Instant};
use gearbox_render::bib::Bib;
use gearbox_render::visual::VisualWorld;

use crate::best::Best;
use crate::controls::Device;
use crate::nadeo::Pending;
use crate::online::Online;
use crate::page_input::PageInput;
use crate::race::{ENDLESS_LAPS, Landmark, LandmarkKind, Race, Status};
use crate::settings::Settings;
use crate::settings_script::Known;
use crate::sound::Sound;
use crate::world::{self, World};

/// Alone on a track that no menu chose.
pub const PLAY_TRACK: &str = "TrackMania/TM_PlayMap_Local";
/// With others on a server.
const SERVER: &str = "TrackMania/TM_TimeAttack_Online";
/// How long one step of the scripts is while the track is still hidden, in milliseconds.
const STEP: f64 = 1000.0 / 60.0;
/// How long those steps may hold up a picture.
const PATIENCE: Duration = Duration::from_millis(12);

/// The rules of a race, as the menus name them.
#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub script: String,
    pub settings: Vec<(String, String)>,
    /// Whether another track comes after this one.
    pub has_next: bool,
    /// How many drive at once, each on a part of the screen.
    pub players: usize,
    /// The server that the race is on, if others drive there.
    pub server: Option<Server>,
}

impl Default for Mode {
    fn default() -> Self {
        Self { script: PLAY_TRACK.into(), settings: Vec::new(), has_next: false, players: 1, server: None }
    }
}

impl Mode {
    /// A race with others on a server, which goes on until somebody chooses another track.
    pub fn on_server(server: Server) -> Self {
        let settings = [("S_TimeLimit", "-1"), ("S_WarmUpNb", "0")];
        let settings = settings.map(|(name, value)| (name.into(), value.into())).into();
        Self { script: SERVER.into(), settings, server: Some(server), ..Self::default() }
    }
}

/// What the rest of the player has to do for a race.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Leave,
    NextTrack,
    /// Choose the next track for everybody on the server.
    ChooseTrack,
    /// Begin again with everybody on the server.
    RestartTrack,
    /// Do what the player chose on the page of settings.
    Change(Change),
    /// Put a text where the system's other programs can paste it.
    Copy(String),
    /// Save the finished run, and tell the race how that went by the number of the task.
    SaveReplay {
        file: String,
        task: u32,
    },
    Sound(String, f32),
    Link(String),
    /// The rules say something in the chat.
    Chat(String),
}

/// A ghost on its way from the internet.
struct Download {
    task: u32,
    answer: Pending<(Best, Option<VisualWorld>)>,
}

pub struct ScriptedRace {
    install: Install,
    downloads: Vec<Download>,
    pub pages: Box<Menus>,
    /// In milliseconds.
    clock: f64,
    seats: Vec<Seat>,
    /// Whether the rules want to go on with the next track, which isn't there yet.
    pub awaits_track: bool,
    /// The runs that the scripts keep, by their numbers.
    kept: HashMap<u32, Arc<Best>>,
    /// The ghosts that are on the track, by the numbers of their showings.
    shown: BTreeMap<u32, Arc<Best>>,
    /// Since when the ghosts drive, if not along with the player.
    ghosts_start: Option<i32>,
    followed: Option<u32>,
    known: Known,
    /// Whether a server moves the cars and starts the races.
    is_online: bool,
    /// To which side the player steers while they watch the others.
    leans: f32,
}

/// Somebody who drives.
#[derive(Clone)]
struct Seat {
    /// Whether the car only stands at the start, or isn't there at all.
    is_waiting: bool,
    /// Whether the scripts have begun the next race, which the server hasn't yet.
    is_early: bool,
    /// How many crossings the scripts have heard of.
    told: usize,
}

const NEW_SEAT: Seat = Seat { is_waiting: true, is_early: false, told: 0 };

/// What the scripts have to know before a race.
pub fn rules(world: &World, mode: &Mode, driver: Driver) -> menus::Rules {
    let race = &world.driver().race;
    let mut settings = mode.settings.clone();
    if race.opponent().is_some() && settings.iter().all(|(name, _)| name != "S_AgainstReplay") {
        settings.push(("S_AgainstReplay".into(), format!("\"{}\"", menus::OPPONENT)));
    }
    menus::Rules {
        script: format!("Modes/{}.Script.txt", mode.script.trim_end_matches(".Script.txt")),
        settings,
        track: track(world),
        record: race.best().map(|best| run(best, &driver.name)),
        opponent: race.opponent().map(|best| run(best, "")),
        screens: if mode.players > 1 { mode.players } else { 0 },
        drivers: drivers(driver, mode.players),
        has_next: mode.has_next,
        server: mode.server.clone(),
    }
}

/// Who plays, and those who share their screen.
fn drivers(first: Driver, players: usize) -> Vec<Driver> {
    let guest = |number: usize| Driver {
        name: format!("Player {number}"),
        account: format!("00000000-0000-0000-0000-{number:012}"),
        club_tag: String::new(),
        zone: first.zone.clone(),
    };
    let guests: Vec<Driver> = (2..=players).map(guest).collect();
    std::iter::once(first).chain(guests).collect()
}

fn track(world: &World) -> Track {
    let landmark = |landmark: &Landmark| menus::Landmark {
        kind: match landmark.kind {
            LandmarkKind::Start => menus::LandmarkKind::Start,
            LandmarkKind::Checkpoint => menus::LandmarkKind::Checkpoint,
            LandmarkKind::LinkedCheckpoint => menus::LandmarkKind::LinkedCheckpoint,
            LandmarkKind::Finish => menus::LandmarkKind::Finish,
            LandmarkKind::StartFinish => menus::LandmarkKind::Multilap,
        },
        group: landmark.order as i32,
        position: landmark.position,
    };
    let time = |time: Option<u32>| time.map_or(-1, |time| time as i32);
    let [author, gold, silver, bronze] = world.medals.map(time);
    let laps = world.driver().race.laps().total;
    let clone = |clone: &AuthorClone| menus::CloneStart { offset: clone.offset_ms, speed: clone.speed };
    let author_name = world.author.clone().unwrap_or_default();
    Track {
        uid: world.uid.clone().unwrap_or_default(),
        name: world.title.clone(),
        file: world.file.display().to_string(),
        author: author_name.clone(),
        author_name,
        environment: "Stadium".into(),
        comments: world.comments.clone(),
        medals: [bronze, silver, gold, author],
        laps: (laps > 0).then_some(laps as i32),
        landmarks: world.landmarks.iter().map(landmark).collect(),
        author_run: world.clones.as_ref().map(|clones| menus::AuthorRun {
            times: clones.checkpoints_ms.clone(),
            clones: clones.starts.iter().map(clone).collect(),
        }),
    }
}

fn run(best: &Best, name: &str) -> Run {
    Run { name: name.into(), times: best.checkpoints_ms.iter().map(|&time| time as i32).collect() }
}

/// What the scripts call an effect, by the text that says it.
fn special(text: &str) -> Option<Special> {
    let (kind, is_up) = match text {
        "Turbo" => ("Turbo", false),
        "Super turbo" => ("Turbo2", false),
        "Ultra turbo" => {
            return Some(Special { kind: "TurboRoulette", strength: 3, is_up: false });
        }
        "Engine off" => ("FreeWheeling", false),
        "No grip" => ("NoGrip", false),
        "No steering" => ("NoSteering", false),
        "Force acceleration" => ("ForceAcceleration", false),
        "Reset" => ("Reset", false),
        "Slow motion" => ("SlowMotion", false),
        "Bumper" => ("Bumper", false),
        "Super bumper" => ("Bumper2", false),
        "Fragile" => ("Fragile", false),
        "No brakes" => ("NoBrakes", false),
        "Cruise control" => ("Cruise", false),
        "Reactor boost up" => ("ReactorBoost_Oriented", true),
        "Reactor boost down" => ("ReactorBoost_Oriented", false),
        "Super reactor boost up" => ("ReactorBoost2_Oriented", true),
        "Super reactor boost down" => ("ReactorBoost2_Oriented", false),
        "Stadium car" => ("VehicleTransform_Reset", false),
        "Snow car" => ("VehicleTransform_CarSnow", false),
        "Rally car" => ("VehicleTransform_CarRally", false),
        "Desert car" => ("VehicleTransform_CarDesert", false),
        _ => return None,
    };
    Some(Special { kind, strength: 0, is_up })
}

impl ScriptedRace {
    pub fn new(pages: Menus, mode: &Mode, install: Install) -> Self {
        Self {
            install,
            downloads: Vec::new(),
            pages: Box::new(pages),
            clock: 0.0,
            seats: vec![NEW_SEAT; mode.players],
            awaits_track: false,
            kept: HashMap::new(),
            shown: BTreeMap::new(),
            ghosts_start: None,
            followed: None,
            known: Known::default(),
            is_online: mode.server.is_some(),
            leans: 0.0,
        }
    }

    /// The settings, if the player changed them on the page.
    pub fn hear_settings(&self) -> Option<Settings> {
        self.known.hear(&self.pages)
    }

    /// Go on with the race on the next track.
    pub fn change_track(&mut self, rules: &menus::Rules) {
        self.awaits_track = false;
        self.seats.fill(NEW_SEAT);
        self.shown.clear();
        (self.ghosts_start, self.followed) = (None, None);
        self.pages.change_track(rules);
    }

    /// Whether the car hears what is pressed, and not a page.
    pub fn is_driving(&self) -> bool {
        !self.is_paused() && !self.pages.wants_directions()
    }

    pub fn is_paused(&self) -> bool {
        self.pages.is_race_menu_open()
    }

    /// Whether the track is still hidden, as the scripts get ready.
    pub fn is_loading(&self) -> bool {
        self.awaits_track || self.pages.holds_loading_screen()
    }

    /// Whether somebody drives, and not only their ghost.
    pub fn has_car(&self) -> bool {
        !self.seats[0].is_waiting && self.followed.is_none()
    }

    /// Move the cars, or what is shown in place of them. Everybody holds something else.
    pub fn drive(&self, world: &mut World, held: &[Vec<(f32, Controls)>], seconds: f32, sound: &mut Sound) {
        let nothing = vec![(seconds, Controls::default())];
        if world.is_shared() {
            for (driver, seat) in self.seats.iter().enumerate() {
                world.choose_driver(driver);
                match seat.is_waiting {
                    true => world.wait(seconds, sound),
                    false => world.advance(held.get(driver).unwrap_or(&nothing), sound),
                }
            }
            return world.choose_driver(0);
        }
        let held = held.first().unwrap_or(&nothing);
        if world.is_in_intro() {
            let controls = held.last().map_or_else(Controls::default, |(_, controls)| *controls);
            return world.advance_intro(seconds, controls, sound);
        }
        if let Some(run) = self.followed.and_then(|followed| self.shown.get(&followed)) {
            let start = self.ghosts_start.unwrap_or_default();
            return world.watch_run(run.clone(), self.clock as f32 - start as f32, seconds, sound);
        }
        if self.seats[0].is_waiting {
            return world.wait(seconds, sound);
        }
        world.advance(held, sound);
    }

    /// Move the cars on a server, which goes on behind every menu.
    pub fn drive_online(
        &mut self,
        world: &mut World,
        online: &mut Online,
        held: &[(f32, Controls)],
        sound: &mut Sound,
    ) {
        self.choose_watched(held);
        if self.pages.is_spectating() {
            self.seats[0].is_waiting = true;
        }
        world.spectate(self.pages.is_spectating(), self.pages.watched());
        let has_started = world.advance_online(online, held, sound);
        self.pages.follow_rivals(&online.others(&world.driver().race));
        if !has_started {
            return;
        }
        let seat = &mut self.seats[0];
        seat.told = 0;
        if std::mem::take(&mut seat.is_early) {
            seat.is_waiting = false;
        } else if !seat.is_waiting {
            self.pages.ask_respawn(0, true);
        }
    }

    /// Steering to a side goes on to the next car while the player watches.
    fn choose_watched(&mut self, held: &[(f32, Controls)]) {
        const LEANS_FROM: f32 = 0.5;
        let steer = held.last().map_or(0.0, |(_, controls)| controls.steer);
        let leans = if steer.abs() < LEANS_FROM { 0.0 } else { steer.signum() };
        let before = std::mem::replace(&mut self.leans, leans);
        if self.pages.is_spectating() && leans != 0.0 && leans != before {
            self.pages.watch_next(leans < 0.0);
        }
    }

    /// Show the table with everybody's times for as long as its key is held.
    pub fn hold_scores(&mut self, is_held: bool) {
        self.pages.hold_scores(is_held);
    }

    /// Tell the scripts what happened, let them go on, and do what they want.
    pub fn follow(
        &mut self,
        world: &mut World,
        edges: [f32; 2],
        device: Device,
        settings: &Settings,
        seconds: f32,
    ) -> Vec<Outcome> {
        self.pages.hold_device(device);
        self.known.tell(&mut self.pages, settings);
        self.receive(world);
        self.tell(world);
        let start = Instant::now();
        self.clock += f64::from(seconds) * 1000.0;
        let mut outcomes = Vec::new();
        loop {
            self.pages.advance(self.clock as i32, edges);
            for order in self.pages.take_orders() {
                self.obey(order, world, &mut outcomes);
            }
            // Nobody sees how they begin, so that goes faster than it does in the game.
            let is_waiting = self.pages.is_waiting() || !self.downloads.is_empty();
            if !self.is_loading() || is_waiting || start.elapsed() > PATIENCE {
                break;
            }
            self.clock += STEP;
        }
        let ghosts = self.shown.iter().filter(|(number, _)| Some(**number) != self.followed);
        let ghosts_ms = self.ghosts_start.map(|start| self.clock as f32 - start as f32);
        world.driver_mut().race.accompany(ghosts.map(|(_, run)| run.clone()).collect(), ghosts_ms);
        world.show_on_podium(self.pages.podium());
        self.hear_wishes(&mut outcomes);
        outcomes
    }

    /// Hand the ghosts that came to the scripts.
    fn receive(&mut self, world: &mut World) {
        for download in std::mem::take(&mut self.downloads) {
            let Some(answer) = download.answer.take() else {
                self.downloads.push(download);
                continue;
            };
            let (best, car) = match answer {
                Ok(downloaded) => downloaded,
                Err(error) => {
                    gearbox_platform::log!("ghost: {error:#}");
                    self.pages.finish_download(download.task, None);
                    continue;
                }
            };
            if let (Some(skin), Some(car)) = (&best.skin, car) {
                world.add_skin(skin.clone(), &car);
            }
            let ghost = run(&best, best.label.as_ref().map_or("", |label| label.name.as_str()));
            // Tasks have numbers that nothing else has, so the run can have the same.
            self.kept.insert(download.task, Arc::new(best));
            self.pages.finish_download(download.task, Some((download.task, &ghost)));
        }
    }

    fn tell(&mut self, world: &mut World) {
        for (driver, text) in world.take_effects() {
            match special(text) {
                Some(special) => self.pages.show_special(driver, special),
                // The scripts have no words for the cars of older games.
                None if driver == 0 => world.driver_mut().notice.show(text),
                None => {}
            }
        }
        if !world.is_in_intro() && !self.is_loading() {
            self.pages.end_intro();
        }
        let motion = |(seat, driver): (&Seat, &crate::world::Driver)| {
            let frame = driver.race.frame();
            Motion {
                time: (!seat.is_waiting).then(|| driver.race.race_ms()),
                speed: frame.speed_kmh(),
                position: frame.position(),
            }
        };
        let motions: Vec<Motion> = self.seats.iter().zip(world.drivers()).map(motion).collect();
        self.pages.follow_motion(&motions);
        if let Some(author_ms) = world.author_ms() {
            self.pages.follow_author(author_ms);
        }
        world.clone_rank = world.clones.is_some().then(|| self.pages.rank_on_car());
        for (number, driver) in world.drivers().enumerate() {
            self.tell_crossings(number, &driver.race, &world.landmarks);
        }
    }

    fn tell_crossings(&mut self, driver: usize, race: &Race, landmarks: &[Landmark]) {
        let seat = &mut self.seats[driver];
        if seat.is_waiting {
            return;
        }
        let crossings = race.crossings();
        for (number, &(place, time)) in crossings.iter().enumerate().skip(seat.told) {
            let is_last = number + 1 == crossings.len();
            let crossing = crossing(race, landmarks.get(place as usize).map(|mark| mark.kind), is_last);
            self.pages.cross(driver, place as usize, time as i32, crossing);
        }
        seat.told = crossings.len();
    }

    fn obey(&mut self, order: Order, world: &mut World, outcomes: &mut Vec<Outcome>) {
        match order {
            // The server says where the cars are. Only the own one has a seat here.
            Order::Spawn { driver: 0, .. } if self.is_online => {
                let is_early = matches!(world.driver().race.status, Status::Finished { .. });
                (self.seats[0].is_waiting, self.seats[0].is_early) = (is_early, is_early);
            }
            Order::Spawn { driver, .. } | Order::Unspawn { driver } | Order::Respawn { driver }
                if driver >= self.seats.len() => {}
            Order::Watch { .. } | Order::Follow(_) if self.is_online => {}
            Order::Spawn { driver, start } => {
                world.choose_driver(driver);
                world.driver_mut().watches = None;
                self.choose_laps(world);
                world.put_at_start();
                world.choose_driver(0);
                self.seats[driver] = Seat { is_waiting: start < 0, ..NEW_SEAT };
            }
            Order::Unspawn { driver } => self.seats[driver].is_waiting = true,
            Order::Respawn { driver } => {
                world.choose_driver(driver);
                world.driver_mut().race.respawn();
                world.choose_driver(0);
            }
            Order::Watch { driver, other } => {
                world.choose_driver(driver);
                world.driver_mut().watches = Some(other);
                world.choose_driver(0);
            }
            Order::Keep { driver, ghost } => {
                let Some(race) = world.drivers().nth(driver).map(|driver| &driver.race) else { return };
                let time = race.checkpoint_times().last().copied().unwrap_or_default();
                self.kept.insert(ghost, Arc::new(race.finished_run(time)));
            }
            Order::Download { address, task } => {
                let (install, known) = (self.install.clone(), world.known_skins());
                let compressed = world.uses_compressed_textures();
                let race = &world.driver().race;
                let (start, session) = (race.start_frame(), race.start_session());
                let answer = Pending::start(move || {
                    let (status, file) = internet::read(&address).map_err(anyhow::Error::msg)?;
                    anyhow::ensure!(status == 200, "the server answered with status {status}");
                    let run = match file.starts_with(b"GBX") {
                        true => Best::from_ghost(&file, start, &install)?,
                        false => Best::from_server(&file, &session)?,
                    };
                    let car = world::load_skin(&run, &known, &install, compressed);
                    Ok((run, car))
                });
                self.downloads.push(Download { task, answer });
            }
            Order::Forget { ghost } => _ = self.kept.remove(&ghost),
            Order::Record { .. } => {
                if let Status::Finished { time_ms } = world.driver().race.status {
                    world.keep_run(time_ms);
                }
            }
            Order::AddGhost { shown, source, label } => {
                let race = &world.driver().race;
                let run = match source {
                    Source::Record => race.best().cloned(),
                    Source::Opponent => race.opponent().cloned(),
                    Source::Drive(kept) => self.kept.get(&kept).cloned(),
                };
                let labeled = |run: Arc<Best>| Arc::new(Best { label: Some(label), ..(*run).clone() });
                self.shown.extend(run.map(|run| (shown, labeled(run))));
            }
            Order::RemoveGhost { shown } => {
                self.shown.remove(&shown);
                if let Some(clones) = &mut world.clones {
                    clones.bibs.retain(|(clone, _)| *clone != shown);
                }
            }
            Order::AddClone { shown } => {
                let clones = world.clones.iter_mut();
                clones.for_each(|clones| clones.bibs.push((shown, Bib::default())));
            }
            Order::LabelClone { shown, text, color } => {
                let mut bibs = world.clones.iter_mut().flat_map(|clones| &mut clones.bibs);
                let Some((_, bib)) = bibs.find(|(clone, _)| *clone == shown) else { return };
                let (number, trigram) = text.split_at_checked(2).unwrap_or((&text, ""));
                *bib = Bib { trigram: trigram.into(), number: number.into(), color: Some(color) };
            }
            Order::StartGhosts(start) => self.ghosts_start = start,
            Order::Follow(shown) => {
                self.followed = shown;
                if shown.is_none() {
                    world.driver_mut().race.stop_watching();
                }
            }
            Order::SaveReplay { file, task, .. } => outcomes.push(Outcome::SaveReplay { file, task }),
            Order::NextTrack => {
                self.awaits_track = true;
                outcomes.push(Outcome::NextTrack);
            }
            Order::ChooseTrack => outcomes.push(Outcome::ChooseTrack),
            Order::RestartTrack => outcomes.push(Outcome::RestartTrack),
            Order::Chat(text) => outcomes.push(Outcome::Chat(text)),
            Order::Leave => outcomes.push(Outcome::Leave),
        }
    }

    /// Let the chosen driver race over as many laps as the rules want.
    fn choose_laps(&self, world: &mut World) {
        let race = &mut world.driver_mut().race;
        if race.laps().total == 0 {
            return;
        }
        match self.pages.laps() {
            Laps::OfTrack => {}
            Laps::Count(laps) => race.set_laps(laps),
            Laps::Endless => race.set_laps(ENDLESS_LAPS),
        }
    }

    fn hear_wishes(&mut self, outcomes: &mut Vec<Outcome>) {
        for wish in self.pages.take_wishes() {
            match wish {
                Wish::Sound(address, decibels) => outcomes.push(Outcome::Sound(address, decibels)),
                Wish::OpenLink(address) => outcomes.push(Outcome::Link(address)),
                Wish::Copy(text) => outcomes.push(Outcome::Copy(text)),
                Wish::Change(change) => outcomes.push(Outcome::Change(change)),
                Wish::Quit => outcomes.push(Outcome::Leave),
                Wish::Title(..) => {}
            }
        }
    }
}

fn crossing(race: &Race, kind: Option<LandmarkKind>, is_last: bool) -> Crossing {
    if is_last && matches!(race.status, Status::Finished { .. }) {
        return Crossing::Finish;
    }
    match kind {
        Some(LandmarkKind::StartFinish | LandmarkKind::Finish) => Crossing::Lap,
        _ => Crossing::Checkpoint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_have_the_names_of_the_scripts() {
        assert_eq!(special("Super turbo").unwrap().kind, "Turbo2");
        assert!(special("Reactor boost up").unwrap().is_up);
        assert!(special("Canyon car").is_none());
    }
}
