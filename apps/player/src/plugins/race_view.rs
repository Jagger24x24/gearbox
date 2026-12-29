//! The game's objects as plugins know them, filled from the player's own race.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_packs::assets::Car;
use gearbox_render::frame::{Frame, Wheel};
use gearbox_script::{Call, IntKind, Native, Type, Value};
use glam::{Mat4, Vec3};

use super::reference::Reference;
use crate::race::{Landmark, LandmarkKind, Status};
use crate::world::World;

/// The player's only account, by a number that means nothing outside of plugins.
const USER: u64 = 256;
/// How the game marks the number of a landmark.
const LANDMARK_ID: u64 = 0x0300_0000;
/// Tells the ghost of the best run from the one of the last run.
const BEST_GHOST: u64 = 1 << 32;
/// The game's own mark on the ghost of the best run, with a letter that can't be seen.
const BEST_RUN: &str = "\u{92}|";
/// What one crossed line takes in the game's memory: its number and its time.
const CROSSING_BYTES: i64 = 8;
/// How far the race clock may drift before it counts as a new race, in ms.
const SAME_RACE: i64 = 60;
/// How the game marks the number of a car.
const MODEL_ID: u64 = 0x0400_0000;
/// The game's number for no car, which leaves a track its own.
const NO_MODEL: u64 = 0xffff_ffff;

/// What plugins may know about the race in a frame.
pub struct RaceView {
    frame: Frame,
    uid: String,
    name: String,
    author: String,
    comments: String,
    /// Author, gold, silver and bronze.
    medals: [i64; 4],
    laps: u32,
    is_lap_race: bool,
    landmarks: Arc<[Landmark]>,
    /// The number of each landmark that was crossed, and when.
    crossings: Vec<(u32, u32)>,
    has_finished: bool,
    is_in_intro: bool,
    best_ms: Option<u32>,
    last_ms: Option<u32>,
    eye: Vec3,
    view_proj: Mat4,
    size: [f32; 2],
    respawns: u32,
    clock: Clock,
    pub is_paused: bool,
    /// The car that a plugin chose in place of the track's own.
    pub forced_car: Option<Car>,
    file_name: String,
    is_online: bool,
}

/// The game's clock and when the race started on it.
#[derive(Clone, Copy, Default)]
pub struct Clock {
    pub now: i64,
    start: i64,
}

impl Clock {
    /// Let the race's time pass, and notice when it starts again.
    fn follow(&mut self, race_ms: i64) {
        if (self.now - self.start - race_ms).abs() > SAME_RACE {
            self.start = self.now - race_ms;
        }
        self.now = self.start + race_ms;
    }
}

impl RaceView {
    pub fn new(world: &World, clock: &mut Clock, size: [f32; 2], seconds: f32, is_paused: bool) -> Self {
        let race = &world.driver().race;
        let laps = race.laps();
        let has_finished = matches!(race.status, Status::Finished { .. });
        if has_finished || is_paused {
            clock.now += i64::from(!is_paused) * (seconds * 1000.0) as i64;
        } else {
            // The clock never runs backwards, so a new race starts later on it.
            clock.now += (seconds * 1000.0) as i64;
            clock.follow(race.race_ms().into());
        }
        let (eye, view_proj) = world.view(size[0] / size[1]);
        Self {
            frame: race.frame(),
            uid: world.uid.clone().unwrap_or_default(),
            name: world.title.clone(),
            author: world.author.clone().unwrap_or_default(),
            comments: world.comments.clone(),
            medals: world.medals.map(|time| time.map_or(-1, i64::from)),
            laps: laps.total.max(1),
            is_lap_race: laps.total > 0,
            landmarks: world.landmarks.clone(),
            crossings: race.crossings(),
            has_finished,
            is_in_intro: world.is_in_intro(),
            best_ms: race.best_ms(),
            last_ms: race.last_ms(),
            eye,
            view_proj,
            size,
            respawns: race.respawn_count(),
            clock: *clock,
            is_paused,
            forced_car: world.forced_car,
            file_name: file_name(&world.file),
            is_online: world.is_online(),
        }
    }

    /// The landmark that the car crossed last, or the one where it started.
    fn crossed(&self) -> u32 {
        let start = || {
            let is = |kind| self.landmarks.iter().position(|landmark| landmark.kind == kind);
            is(LandmarkKind::Start).or_else(|| is(LandmarkKind::StartFinish)).unwrap_or(0) as u32
        };
        self.crossings.last().map_or_else(start, |(number, _)| *number)
    }

    /// Where the track would be in the game, whose folders have fixed names.
    pub fn windows_path(&self) -> String {
        format!("C:\\Users\\Player\\Documents\\Trackmania\\Maps\\{}", self.file_name)
    }

    fn landmark(&self, number: u64) -> Option<&Landmark> {
        self.landmarks.get(number as usize)
    }
}

/// The name by which plugins know a track's file.
pub fn file_name(file: &Path) -> String {
    file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn known_cars() -> impl Iterator<Item = Car> {
    Car::ALL.into_iter().chain(Car::CLASSIC)
}

/// The game's number for a car.
pub fn model_id(car: Option<Car>) -> Value {
    id(car.map_or(NO_MODEL, |car| MODEL_ID | car as u64))
}

/// The car behind one of those numbers.
pub fn model_car(number: u64) -> Option<Car> {
    known_cars().find(|&car| MODEL_ID | car as u64 == number)
}

/// An object of the game, known by its class and a number.
pub fn object(class: &str, number: u64) -> Value {
    Native::value(class, number, ())
}

fn list(class: &str, items: Vec<Value>) -> Value {
    Value::array(Type::Handle(Type::Named(class.into()).into()), items)
}

/// What a wheel is called after its place: front and left are where z and x are positive.
fn wheel(frame: &Frame, name: &str) -> Wheel {
    let (is_front, is_left) = (name.starts_with('F'), name[1..].starts_with('L'));
    let is_it =
        |wheel: &&Wheel| (wheel.position[2] > 0.0) == is_front && (wheel.position[0] > 0.0) == is_left;
    frame.wheels.iter().find(is_it).copied().unwrap_or_default()
}

/// The four wheels in the order of `VehicleState`.
pub fn wheel_number(view: &RaceView, number: i64) -> Wheel {
    let names = ["FL", "FR", "RL", "RR"];
    wheel(&view.frame, names[number.clamp(0, 3) as usize])
}

fn has(frame: &Frame, effects: &[ActiveEffects]) -> bool {
    effects.iter().any(|effect| frame.effects & effect.0 != 0)
}

pub fn engine_rpm(view: &RaceView) -> f32 {
    view.frame.rpm
}

fn speed_along(frame: &Frame, axis: usize) -> f32 {
    glam::Vec3::from(frame.velocity()).dot(frame.axis(axis).into())
}

pub fn side_speed(view: &RaceView) -> f32 {
    speed_along(&view.frame, 0)
}

pub fn vehicle(view: &RaceView) -> i64 {
    // Plugins only know the cars of the 2020 game.
    match view.frame.model.modern() {
        Car::Snow => 2,
        Car::Rally => 3,
        Car::Desert => 4,
        _ => 1,
    }
}

fn car_state(view: &RaceView, reference: &Reference, name: &str) -> Option<Value> {
    let frame = &view.frame;
    let kind = |kind: &str, name: &str| reference.value(kind, name);
    let ups = [ActiveEffects::REACTOR_UP, ActiveEffects::REACTOR_2_UP];
    let downs = [ActiveEffects::REACTOR_DOWN, ActiveEffects::REACTOR_2_DOWN];
    Some(match name {
        "InputSteer" => Value::Float(frame.controls.steer),
        "InputGasPedal" => Value::Float(frame.controls.gas),
        "InputBrakePedal" => Value::Float(frame.controls.brake),
        "InputIsBraking" => Value::Bool(frame.controls.brake > 0.0),
        "ReactorBoostLvl" => kind(
            "ESceneVehicleVisReactorBoostLvl",
            match () {
                () if has(frame, &[ups[1], downs[1]]) => "Lvl2",
                () if has(frame, &[ups[0], downs[0]]) => "Lvl1",
                () => "None",
            },
        ),
        "ReactorBoostType" => kind(
            "ESceneVehicleVisReactorBoostType",
            match (has(frame, &ups), has(frame, &downs)) {
                (true, true) => "UpAndDown",
                (true, false) => "Up",
                (false, true) => "Down",
                (false, false) => "None",
            },
        ),
        "IsTurbo" => Value::Bool(has(frame, &[ActiveEffects::TURBO, ActiveEffects::TURBO_2])),
        "TurboTime" => Value::Float(f32::from(has(frame, &[ActiveEffects::TURBO, ActiveEffects::TURBO_2]))),
        "EngineOn" => Value::Bool(!has(frame, &[ActiveEffects::ENGINE_OFF])),
        "IsGroundContact" => Value::Bool(frame.is_grounded()),
        "SpoilerOpenNormed" => Value::Float(frame.bodywork.spoiler),
        "AirBrakeNormed" => Value::Float(frame.bodywork.air_brake),
        "WingsOpenNormed" => Value::Float(frame.bodywork.wings),
        "WetnessValue01" => Value::Float(frame.wetness),
        "IsTopContact" => Value::Bool(frame.body_contact),
        "CurGear" => Value::uint(frame.gear.into()),
        "FrontSpeed" => Value::Float(speed_along(frame, 2)),
        "WorldVel" => Value::vec3(frame.velocity()),
        "Position" => Value::vec3(frame.position()),
        "Left" => Value::vec3(frame.axis(0)),
        "Up" | "WorldCarUp" => Value::vec3(frame.axis(1)),
        "Dir" => Value::vec3(frame.axis(2)),
        "RaceStartTime" => Value::uint(view.clock.start.max(0) as u64),
        "SimulationTimeCoef" => Value::Float(if frame.slow_motion > 0 { 0.5 } else { 1.0 }),
        "BulletTimeNormed" => Value::Float(if frame.slow_motion > 0 { 1.0 } else { 0.0 }),
        _ if ["FL", "FR", "RL", "RR"].iter().any(|start| name.starts_with(start)) => {
            let wheel = wheel(frame, name);
            match &name[2..] {
                "SteerAngle" => Value::Float(wheel.steer),
                "WheelRot" => Value::Float(wheel.spin),
                "DamperLen" => Value::Float(wheel.travel),
                "Icing01" => Value::Float(wheel.ice),
                "TireWear01" => Value::Float(wheel.wear),
                "BreakNormedCoef" => Value::Float(wheel.damage),
                "SlipCoef" => Value::Float(wheel.slip.clamp(0.0, 1.0)),
                "GroundContactMaterial" => {
                    let material = if wheel.contact { i64::from(wheel.material) } else { 80 };
                    match reference.enumeration("EPlugSurfaceMaterialId") {
                        Some(kind) => Value::Enum(material as i32, kind),
                        None => Value::int(material),
                    }
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// What a member of one of the game's objects holds.
pub fn field(
    view: Option<&RaceView>,
    player: &str,
    reference: &Reference,
    native: &Native,
    name: &str,
) -> Result<Value> {
    let class = &*native.class;
    let found = match view {
        Some(view) => known_field(view, player, reference, class, native.number, name),
        None => menu_field(class, name),
    };
    if let Some(value) = found.or_else(|| shared_field(player, class, native.number, name)) {
        return Ok(value);
    }
    match reference.empty_member(class, name) {
        Some(value) => Ok(value),
        None => bail!("{class} has no {name}"),
    }
}

/// What is there during a race and in the menus alike.
fn shared_field(player: &str, class: &str, number: u64, name: &str) -> Option<Value> {
    Some(match (class, name) {
        ("MwId", "Value") => Value::uint(number),
        ("CTrackMania", "LocalPlayerInfo") => object("CTrackManiaPlayerInfo", 1),
        ("CTrackManiaPlayerInfo", "Name") => Value::Text(player.into()),
        ("CTrackMania", "SystemPlatform") => object("CSystemPlatformScript", 1),
        ("CSystemConfig", "Display") => object("CSystemConfigDisplay", 1),
        ("CTrackMania", "Viewport") => object("CHmsViewport", 1),
        ("CTrackMania", "Network") => object("CTrackManiaNetwork", 1),
        ("CTrackMania", "ManiaTitleControlScriptAPI") => object("CGameManiaTitleControlScriptAPI", 1),
        ("CGameManiaTitleControlScriptAPI", "IsReady") => Value::Bool(true),
        ("CTrackManiaNetwork", "ServerInfo") => object("CTrackManiaNetworkServerInfo", 1),
        ("CTrackMania", "Switcher") => object("CGameSwitcher", 1),
        // New pictures can be used at any time here, so it always looks like the main menu.
        ("CGameSwitcher", "ModuleStack") => list("CGameSwitcherModule", vec![object("CTrackManiaMenus", 1)]),
        ("CTrackMania", "MenuManager") => object("CGameManiaPlanetMenus", 1),
        (_, "MenuCustom_CurrentManiaApp") => object("CGameManiaAppTitle", 1),
        ("CGameManiaAppTitle", "DataFileMgr") => object("CGameDataFileManagerScript", 1),
        ("CTrackMania", "InputPort") => object("CInputPortDx8", 1),
        ("CTrackMania", "UserManagerScript") => object("CGameUserManagerScript", 1),
        ("CTrackMania", "LoadProgress") => object("CGameLoadProgress", 1),
        ("CTrackMania", "ManiaPlanetScriptAPI") => object("CGameManiaPlanetScriptAPI", 1),
        ("CTrackManiaNetwork", "PlaygroundClientScriptAPI") => object("CGamePlaygroundClientScriptAPI", 1),
        ("CGameUserManagerScript", "Users") => list("CGameUserScript", vec![object("CGameUserScript", USER)]),
        ("CGameUserScript", "Id") => id(USER),
        _ => return None,
    })
}

fn menu_field(class: &str, name: &str) -> Option<Value> {
    // Every other object is missing, like in the game.
    let is_missing =
        class == "CTrackMania" && matches!(name, "RootMap" | "CurrentPlayground" | "PlaygroundScript");
    is_missing.then_some(Value::Null)
}

fn id(number: u64) -> Value {
    Native::value("MwId", number, ())
}

fn known_field(
    view: &RaceView,
    player: &str,
    reference: &Reference,
    class: &str,
    number: u64,
    name: &str,
) -> Option<Value> {
    let text = |text: &str| Value::Text(text.into());
    let sequence = |name: &str| reference.value("CGamePlaygroundUIConfig::EUISequence", name);
    let now = || Value::uint(view.clock.now.max(0) as u64);
    let landmark = || view.landmark(number);
    let is_kind = |kind| Some(Value::Bool(landmark()?.kind == kind));
    Some(match (class, name) {
        ("CSceneVehicleVisState", _) => return car_state(view, reference, name),
        ("CSceneVehicleVis", "AsyncState") => object("CSceneVehicleVisState", 1),
        ("CTrackMania", "RootMap") | ("CSmArenaClient", "Map") => object("CGameCtnChallenge", 1),
        ("CTrackMania", "CurrentPlayground") => object("CSmArenaClient", 1),
        // Only a server runs the script of its race.
        ("CTrackMania", "PlaygroundScript") if view.is_online => Value::Null,
        ("CTrackMania", "PlaygroundScript") => object("CSmArenaRulesMode", 1),
        ("CTrackMania", "GameScene") => object("ISceneVis", 1),
        ("CGameCtnChallenge", "IdName" | "EdChallengeId") => text(&view.uid),
        ("CGameCtnChallenge", "Id") => id(1000),
        ("CGameCtnChallenge", "MapInfo") => object("CGameCtnChallengeInfo", 1),
        ("CGameCtnChallenge", "MapName") => text(&view.name),
        ("CGameCtnChallenge", "AuthorNickName") => text(&view.author),
        ("CGameCtnChallenge", "Comments") => text(&view.comments),
        ("CGameCtnChallenge", "MapType") => text("TrackMania\\TM_Race"),
        ("CGameCtnChallenge", "TMObjective_AuthorTime") => Value::uint(view.medals[0] as u64),
        ("CGameCtnChallenge", "TMObjective_GoldTime") => Value::uint(view.medals[1] as u64),
        ("CGameCtnChallenge", "TMObjective_SilverTime") => Value::uint(view.medals[2] as u64),
        ("CGameCtnChallenge", "TMObjective_BronzeTime") => Value::uint(view.medals[3] as u64),
        ("CGameCtnChallenge", "TMObjective_IsLapRace") => Value::Bool(view.is_lap_race),
        ("CGameCtnChallenge", "TMObjective_NbLaps") => Value::uint(view.laps.into()),
        ("CGameCtnChallengeInfo", "MapUid" | "IdName") => text(&view.uid),
        ("CGameCtnChallengeInfo", "FileName") => text(&view.file_name),
        ("CGameCtnChallengeInfo", "MapType") => text("TrackMania\\TM_Race"),
        ("CGameCtnChallengeInfo", "Fid") => object("CSystemFidFile", 1),
        ("CGameCtnChallengeInfo", "Name" | "NameForUi") => text(&view.name),
        ("CGameCtnChallengeInfo", "AuthorNickName") => text(&view.author),
        ("CGameCtnChallengeInfo", "TMObjective_NbLaps") => Value::uint(view.laps.into()),
        ("CSmArenaClient", "Arena") => object("CSmArena", 1),
        ("CSmArenaClient", "GameTerminals") => list("CGameTerminal", vec![object("CGameTerminal", 1)]),
        ("CSmArenaClient", "Players") => list("CGamePlayer", vec![object("CSmPlayer", 1)]),
        ("CSmArenaClient", "UIConfigs") => {
            list("CGamePlaygroundUIConfig", vec![object("CGamePlaygroundUIConfig", 1)])
        }
        ("CSmArenaClient", "Interface") => object("CGamePlaygroundInterface", 1),
        ("CGamePlaygroundInterface", "ManialinkScriptHandler") => {
            object("CGameScriptHandlerPlaygroundInterface", 1)
        }
        ("CSmArena", "Players") => list("CSmPlayer", vec![object("CSmPlayer", 1)]),
        ("CSmArena", "MapLandmarks") => {
            let numbers = 0..view.landmarks.len() as u64;
            let landmarks = numbers.map(|number| object("CGameScriptMapLandmark", number));
            list("CGameScriptMapLandmark", landmarks.collect())
        }
        ("CGameScriptMapLandmark", "Tag") => text(match landmark()?.kind {
            LandmarkKind::Start => "Spawn",
            LandmarkKind::Checkpoint => "Checkpoint",
            LandmarkKind::LinkedCheckpoint => "LinkedCheckpoint",
            LandmarkKind::Finish => "Goal",
            LandmarkKind::StartFinish => "StartFinish",
        }),
        ("CGameScriptMapLandmark", "Order") => Value::uint(landmark()?.order.into()),
        ("CGameScriptMapLandmark", "Position") => Value::vec3(landmark()?.position),
        ("CGameScriptMapLandmark", "MarkerId") => id(number | LANDMARK_ID),
        ("CGameScriptMapLandmark", "Waypoint") => match landmark()?.kind {
            LandmarkKind::Start => Value::Null,
            _ => object("CGameScriptMapWaypoint", number),
        },
        ("CGameScriptMapWaypoint", "IsFinish") => return is_kind(LandmarkKind::Finish),
        ("CGameScriptMapWaypoint", "IsMultiLap") => return is_kind(LandmarkKind::StartFinish),
        ("CGameTerminal", "GUIPlayer" | "ControlledPlayer") => object("CSmPlayer", 1),
        ("CGameTerminal", "UISequence_Current") | ("CGamePlaygroundUIConfig", "UISequence") => {
            sequence(match (view.is_in_intro, view.has_finished) {
                (true, _) => "Intro",
                (false, true) => "Finish",
                (false, false) => "Playing",
            })
        }
        ("CSmPlayer", "ScriptAPI") => object("CSmScriptPlayer", 1),
        ("CSmPlayer", "User") => object("CTrackManiaPlayerInfo", 1),
        ("CSmPlayer", "Score") | ("CSmScriptPlayer", "Score") => object("CSmArenaScore", 1),
        ("CSmPlayer", "CurrentLaunchedRespawnLandmarkIndex") => Value::uint(view.crossed().into()),
        ("CSmPlayer" | "CSmScriptPlayer", "StartTime") => Value::int(view.clock.start),
        ("CSmScriptPlayer", "Post") => {
            let post = if view.clock.now < view.clock.start { "Char" } else { "CarDriver" };
            reference.value("CSmScriptPlayer::EPost", post)
        }
        ("CSmScriptPlayer", "CurrentRaceTime" | "CurrentLapTime") => {
            Value::int(view.clock.now - view.clock.start)
        }
        ("CSmScriptPlayer", "Name") => text(player),
        ("CSmScriptPlayer", "Speed") => Value::Float(view.frame.speed()),
        ("CSmScriptPlayer", "Position") => Value::vec3(view.frame.position()),
        ("CSmScriptPlayer", "EngineCurGear") => Value::int(view.frame.gear.into()),
        ("CSmScriptPlayer", "EngineRpm") => Value::Float(view.frame.rpm),
        ("CSmScriptPlayer", "InputSteer") => Value::Float(view.frame.controls.steer),
        ("CSmScriptPlayer", "InputGasPedal") => Value::Float(view.frame.controls.gas),
        ("CSmScriptPlayer", "InputIsBraking") => Value::Bool(view.frame.controls.brake > 0.0),
        ("CSmArenaScore", "NbRespawnsRequested") => Value::uint(view.respawns.into()),
        ("CSmArenaRulesMode", "Now") | ("CGamePlaygroundClientScriptAPI", "GameTime") => now(),
        ("CSmArenaRulesMode", "DataFileMgr") => object("CGameDataFileManagerScript", 1),
        // The best run comes first and the last one behind it. Their numbers are their times.
        ("CGameDataFileManagerScript", "Ghosts") => {
            let best = view.best_ms.map(|time| object("CGameGhostScript", BEST_GHOST | u64::from(time)));
            let last = view.last_ms.map(|time| object("CGameGhostScript", time.into()));
            list("CGameGhostScript", best.into_iter().chain(last).collect())
        }
        ("CGameGhostScript", "Nickname") => text(player),
        ("CGameGhostScript", "Trigram") => text(if number & BEST_GHOST != 0 { BEST_RUN } else { "" }),
        ("CGameGhostScript", "Result") => object("CTmRaceResultNod", number & !BEST_GHOST),
        ("CTmRaceResultNod", "Time") => Value::uint(number),
        // The first of the ghosts belongs to nobody, which is what plugins expect.
        ("CGameCtnReplayRecord", "Ghosts") => {
            list("CGameCtnGhost", (0..2).map(|number| object("CGameCtnGhost", number)).collect())
        }
        ("CGameCtnGhost", "GhostNickname") => text(if number == 1 { player } else { "" }),
        ("CGamePlaygroundClientScriptAPI", "IsInGameMenuDisplayed")
        | ("CGameManiaPlanetScriptAPI", "ActiveContext_InGameMenuDisplayed") => Value::Bool(view.is_paused),
        ("CGamePlaygroundClientScriptAPI", "UI") => object("CGamePlaygroundUIConfig", 1),
        ("CTrackManiaNetwork", "ClientManiaAppPlayground") => object("CGameManiaAppPlayground", 1),
        ("CGameManiaAppPlayground", "ScoreMgr") => object("CGameScoreAndLeaderBoardManagerScript", 1),
        ("CGameManiaAppPlayground", "UserMgr") => object("CGameUserManagerScript", 1),
        ("CGameManiaAppPlayground", "UI") => object("CGamePlaygroundUIConfig", 1),
        _ => return None,
    })
}

/// Call a function of one of the game's objects.
pub fn method(
    view: Option<&RaceView>,
    player: &str,
    native: &Native,
    name: &str,
    call: &Call,
) -> Result<Option<Value>> {
    let Some(view) = view else { return Ok(None) };
    Ok(Some(match (&*native.class, name) {
        ("CGameScoreAndLeaderBoardManagerScript", "Map_GetRecord_v2" | "Map_GetRecord") => {
            // The game has the largest number for no record.
            let is_here = call.str(1)? == view.uid;
            Value::uint(view.best_ms.filter(|_| is_here).unwrap_or(u32::MAX).into())
        }
        ("CGameScoreAndLeaderBoardManagerScript", "Map_GetMedal") => {
            let best = view.best_ms.map_or(i64::MAX, i64::from);
            Value::int(view.medals.iter().filter(|time| best <= **time).count() as i64)
        }
        ("CSmArenaRulesMode", "ItemList_Add") => model_id(Car::from_name(call.str(0)?)),
        ("CSmArenaRulesMode", "GetPlayerFromLogin") => object("CSmScriptPlayer", 1),
        // Loading a track closes the menu here.
        ("CGameScriptHandlerPlaygroundInterface", "CloseInGameMenu") => Value::Void,
        ("CSmPlayer", "GetName") => Value::Text(player.into()),
        _ => return Ok(None),
    }))
}

/// What plugins read from the game's memory because it has no name there: the lines that the car crossed.
/// They are told to be at the start of the memory, one after the other.
pub fn memory(view: Option<&RaceView>, name: &str, call: &Call) -> Result<Value> {
    let crossings = view.map_or(&[][..], |view| &view.crossings);
    let class = match call.get(0)? {
        Value::Native(object) => &*object.class,
        _ => "",
    };
    Ok(match (name, class) {
        ("GetOffsetNod", "CSmArena") => object("CGameCtnReplayRecord", 1),
        ("GetOffsetUint64", "CGameCtnGhost") => Value::Int(0, IntKind::U64),
        ("GetOffsetUint32", "CGameCtnGhost") => Value::uint(crossings.len() as u64),
        ("ReadNat2", _) => {
            let place = usize::try_from(call.whole(0)? / CROSSING_BYTES)?;
            let (number, time_ms) = crossings.get(place).context("there is no such crossing")?;
            Value::nat2([*number as f32, *time_ms as f32])
        }
        _ => bail!("plugins can't read the game's memory here"),
    })
}

/// Answer for Openplanet's own `Camera`.
pub fn camera(view: Option<&RaceView>, name: &str, call: &Call) -> Result<Option<Value>> {
    if name == "GetCurrentPosition" {
        return Ok(Some(Value::vec3(view.map_or([0.0; 3], |view| view.eye.to_array()))));
    }
    if matches!(name, "GetCurrent" | "FindCurrent") {
        return Ok(Some(view.map_or(Value::Null, |_| object("CHmsCamera", 1))));
    }
    if !matches!(name, "ToScreen" | "ToScreenSpace" | "IsBehind") {
        return Ok(None);
    }
    let [x, y, z, _] = call.get(0)?.vector()?;
    let shown = view.map(|view| on_screen(&view.view_proj, view.size, Vec3::new(x, y, z)));
    // Without a camera everything is behind it.
    let [x, y, depth] = shown.unwrap_or([0.0, 0.0, 1.0]);
    Ok(Some(match name {
        "ToScreen" => Value::vec3([x, y, depth]),
        "ToScreenSpace" => Value::vec2([x, y]),
        _ => Value::Bool(depth > 0.0),
    }))
}

/// The pixel where a point is shown, and how far it is behind the camera.
fn on_screen(view_proj: &Mat4, size: [f32; 2], point: Vec3) -> [f32; 3] {
    let shown = *view_proj * point.extend(1.0);
    if shown.w == 0.0 {
        return [0.0; 3];
    }
    let [x, y] = [shown.x / shown.w, -shown.y / shown.w];
    [(x + 1.0) / 2.0 * size[0], (y + 1.0) / 2.0 * size[1], -shown.w]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cars_are_known_by_their_numbers() {
        for car in known_cars().map(Some).chain([None]) {
            let Value::Native(id) = model_id(car) else { panic!("no id") };
            assert_eq!(model_car(id.number), car);
        }
    }

    #[test]
    fn points_ahead_have_a_pixel_and_a_negative_depth() {
        let projection = glam::camera::rh::proj::directx::perspective_infinite_reverse(1.0, 2.0, 0.1);
        let show = |point: [f32; 3]| on_screen(&projection, [200.0, 100.0], point.into());
        assert_eq!(show([0.0, 0.0, -5.0]), [100.0, 50.0, -5.0]);
        let above = show([0.0, 1.0, -5.0]);
        assert!(above[1] < 50.0);
        assert!(show([0.0, 0.0, 5.0])[2] > 0.0);
    }
}
