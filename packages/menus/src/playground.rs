//! A race as the scripts of the game run it: one script makes the rules, another shows what the players
//! see, and both find the track, the players and their times in here.
//!
//! Driving itself happens elsewhere. It says what the cars do, and hears what the rules make of it.

use std::collections::VecDeque;

use anyhow::Result;
use gearbox_maniascript::library::translated;
use gearbox_maniascript::{Object, Symbol, Value};

use crate::markup::{self, Element};
use crate::tasks;
use crate::world::{Layer, LayerKind, World};

/// The objects that only a race has, with their classes.
const MANAGERS: [(&str, &str); 8] = [
    ("Mode", "CSmMode"),
    ("UIManager", "CUIConfigMgr"),
    ("UIAll", "CUIConfig"),
    ("ClientUI", "CUIConfig"),
    // What the pages for everybody go by when several share the screen.
    ("CommonUI", "CUIConfig"),
    ("GhostMgr", "CGhostManager"),
    ("Playground", "CSmArenaClient"),
    ("XmlRpc", "CXmlRpc"),
];
/// What the scripts of the pages of a race are.
pub const PAGE: &str = "CSmMlScriptIngame";
pub const APP_EVENT: &str = "CManiaAppPlaygroundEvent";
/// The things of a race are numbered from here, so that they are never taken for those of the menus.
pub const FIRST_ID: u32 = 1 << 30;
/// In the rules of campaigns the game itself keeps the record. Those of single tracks ask for it.
const CAMPAIGN: &str = "TM_Campaign_Local";
/// How long the services seem to need for a record, in milliseconds.
const KEEPING: i32 = 500;
const NO_TIME: i32 = -1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandmarkKind {
    Start,
    Checkpoint,
    /// One of several that count as one.
    LinkedCheckpoint,
    Finish,
    /// The start and the finish of a lap.
    Multilap,
}

/// A place of the track that counts for the race.
#[derive(Clone, Debug)]
pub struct Landmark {
    pub kind: LandmarkKind,
    pub group: i32,
    pub position: [f32; 3],
}

/// The track, as far as scripts ask about it.
#[derive(Clone, Debug, Default)]
pub struct Track {
    pub uid: String,
    pub name: String,
    pub file: String,
    pub author: String,
    pub author_name: String,
    pub environment: String,
    pub comments: String,
    /// The times for the medals from bronze to the author's, or less than nothing.
    pub medals: [i32; 4],
    /// How many laps a race has, on a track with laps.
    pub laps: Option<i32>,
    pub landmarks: Vec<Landmark>,
    /// The author's run, on a track with clones to overtake.
    pub author_run: Option<AuthorRun>,
}

#[derive(Clone, Debug)]
pub struct AuthorRun {
    pub times: Vec<i32>,
    pub clones: Vec<CloneStart>,
}

/// When a clone of the author's car sets off, in milliseconds, and how fast it drives the author's run.
#[derive(Clone, Copy, Debug)]
pub struct CloneStart {
    pub offset: i32,
    pub speed: f32,
}

/// Someone who drives here.
#[derive(Clone, Debug, Default)]
pub struct Driver {
    pub name: String,
    pub account: String,
    /// The tag of a club that they wear, or nothing.
    pub club_tag: String,
    pub zone: String,
}

/// Which race to run, and with whom.
#[derive(Clone, Debug)]
pub struct Rules {
    /// The script that makes the rules, by its path.
    pub script: String,
    /// The settings of the script that aren't what they are at first, as they are written in it.
    pub settings: Vec<(String, String)>,
    pub track: Track,
    pub drivers: Vec<Driver>,
    /// How many share the screen, or none.
    pub screens: usize,
    /// The best run on the track so far.
    pub record: Option<Run>,
    /// The run of the replay to race against, which the scripts then load as [`OPPONENT`].
    pub opponent: Option<Run>,
    /// Whether another track comes after this one.
    pub has_next: bool,
    /// The server that the race is on, if others drive there.
    pub server: Option<Server>,
}

/// A server, as far as scripts ask about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    /// Whether this player decides what is driven there.
    pub is_own: bool,
}

/// Somebody who drives along from another computer.
#[derive(Clone, Debug, Default)]
pub struct Rival {
    /// What the server calls them.
    pub number: u8,
    pub name: String,
    /// The tag of a club that they wear, or nothing.
    pub club_tag: String,
    /// Where they are at home, like `World|Europe|France`.
    pub zone: String,
    /// Whether their car is on the track, and they don't only watch.
    pub has_car: bool,
    /// Their best time, if they have one.
    pub best: Option<i32>,
    /// What they have passed in this race, and when.
    pub times: Vec<i32>,
    /// How many times a whole race has.
    pub race_length: usize,
}

/// Where scripts find the replay that was chosen to race against.
pub const OPPONENT: &str = "*vsreplayopponents*";

/// The settings that the menus write for a race, as a script has them.
pub fn read_settings(source: &str) -> Vec<(String, String)> {
    let Ok(root) = markup::elements(source) else { return Vec::new() };
    let settings = root.children.iter().flat_map(|child| &child.children);
    let settings = settings.filter(|setting| setting.name == "setting");
    let read = |setting: &Element| {
        let find = |name: &str| setting.attributes.iter().find(|(known, _)| known == name);
        let part = |name: &str| find(name).map(|(_, value)| value.as_str());
        Some((part("name")?.to_owned(), literal(part("value")?, part("type").unwrap_or("text"))?))
    };
    settings.filter_map(read).collect()
}

fn literal(value: &str, kind: &str) -> Option<String> {
    Some(match kind {
        "integer" => value.trim().parse::<i32>().ok()?.to_string(),
        "real" => format!("{:?}", value.trim().parse::<f32>().ok()?),
        "boolean" => if matches!(value.trim(), "1" | "true" | "True") { "True" } else { "False" }.into(),
        _ => format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")),
    })
}

/// The times of a run at every checkpoint and at the finish.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub name: String,
    pub times: Vec<i32>,
}

/// What a car does at the moment.
#[derive(Clone, Copy, Debug, Default)]
pub struct Motion {
    /// How long the race has been on, or less than nothing before the start.
    pub time: Option<i32>,
    /// In kilometers per hour.
    pub speed: f32,
    pub position: [f32; 3],
}

/// What crossing a landmark is for the race.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crossing {
    Checkpoint,
    /// The end of a lap, with more to come.
    Lap,
    Finish,
}

/// Something of a track that changes how a car drives, by the names that scripts have for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Special {
    pub kind: &'static str,
    /// Which of its three strengths a boost by chance has.
    pub strength: u8,
    pub is_up: bool,
}

/// Where the driving of a ghost comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The best run that was kept.
    Record,
    /// What a driver has driven since the start, kept under this number.
    Drive(u32),
    /// The replay that was chosen to race against.
    Opponent,
}

/// What is written over a ghost and on its back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    /// Three letters or fewer, or nothing if the driver chose none.
    pub trigram: String,
}

/// What the rules want from the driving.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// Put a car at the start, to go at this time.
    Spawn {
        driver: usize,
        start: i32,
    },
    Unspawn {
        driver: usize,
    },
    /// Put a car back to where it last crossed something.
    Respawn {
        driver: usize,
    },
    /// Keep what a driver has driven until now.
    Keep {
        driver: usize,
        ghost: u32,
    },
    /// A run is the best one now.
    Record {
        source: Source,
    },
    /// Show a ghost, by the number of this showing of it.
    AddGhost {
        shown: u32,
        source: Source,
        label: Label,
    },
    RemoveGhost {
        shown: u32,
    },
    /// Show the next of the track's clones, by the number of this showing of it.
    AddClone {
        shown: u32,
    },
    /// Write something on the back of a clone, in this color.
    LabelClone {
        shown: u32,
        text: String,
        color: [f32; 3],
    },
    /// Let the ghosts drive from this time on, or with the player again.
    StartGhosts(Option<i32>),
    /// Look at a ghost, or at the player again.
    Follow(Option<u32>),
    /// Look at the car of another driver from the part of the screen of this one.
    Watch {
        driver: usize,
        other: usize,
    },
    SaveReplay {
        source: Source,
        file: String,
        task: u32,
    },
    /// Get a ghost from the internet, and answer the task.
    Download {
        address: String,
        task: u32,
    },
    /// A run that was kept isn't needed any more.
    Forget {
        ghost: u32,
    },
    /// The rules are done with the track, and go on with the next one.
    NextTrack,
    /// Choose what everybody on the server drives on next.
    ChooseTrack,
    /// Begin again with everybody on the server.
    RestartTrack,
    /// The race is over.
    Leave,
    /// The rules say something in the chat.
    Chat(String),
}

/// How long a race is on a track with laps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Laps {
    /// As many as the track says.
    OfTrack,
    Count(u32),
    Endless,
}

struct Player {
    record: u32,
    score: u32,
    /// What the rules say about their screen.
    ui: u32,
    /// The same as the pages see it.
    client: u32,
    /// Somebody on another computer.
    rival: Option<Remote>,
}

/// What the scripts know of a rival.
struct Remote {
    number: u8,
    best: Option<i32>,
    /// How many times of this race were told.
    told: usize,
}

pub struct Playground {
    pub mode_events: VecDeque<Value>,
    pub ui_events: VecDeque<Value>,
    pub orders: Vec<Order>,
    pub is_menu_open: bool,
    /// Whether somebody holds the key for the table with everybody's times.
    pub wants_scores: bool,
    /// Whether the flight over the track before the start is over.
    pub is_intro_over: bool,
    /// Whether every finish counts without the rules asking for it.
    keeps_records: bool,
    /// When the services will have heard of the last finish.
    kept_at: Option<i32>,
    /// Whether the rules were done with the track.
    is_over: bool,
    landmarks: Vec<Value>,
    players: Vec<Player>,
    record: Option<Run>,
    opponent: Option<Run>,
    track: String,
    pub screens: usize,
    is_loaded: bool,
    /// Whether the player only watches the others on a server, and whom, by the server's number.
    pub is_spectating: bool,
    pub watched: Option<u8>,
    author_run: Option<AuthorRun>,
    /// When the author was closest to where the car is.
    pub author_time: i32,
}

fn no_items() -> Value {
    Value::list(Vec::new())
}

fn times(times: &[i32]) -> Value {
    Value::list(times.iter().map(|time| Value::Integer(*time)).collect())
}

fn id_of(value: Option<&Value>) -> u32 {
    match value {
        Some(Value::Object(object)) => object.id,
        Some(Value::Ident(id)) => *id,
        _ => 0,
    }
}

impl Playground {
    pub fn new(world: &mut World, rules: &Rules) -> Self {
        world.begin_race();
        for (name, class) in MANAGERS {
            if let Some(object) = world.record(class, []).object() {
                world.managers.insert(name, object.id);
            }
        }
        // The ghosts change all the time, so they are looked up.
        let files = world.managers.get("DataFileMgr").and_then(|files| world.records.get_mut(files));
        if let Some(files) = files {
            files.fields.remove(&Symbol::new("Ghosts"));
        }
        let landmarks = fill_track(world, rules);
        fill_managers(world, rules.server.as_ref());
        let players = rules.drivers.iter().enumerate();
        let players = players.map(|(seat, driver)| Player::new(world, seat, driver)).collect();
        Self {
            mode_events: VecDeque::new(),
            ui_events: VecDeque::new(),
            orders: Vec::new(),
            is_menu_open: false,
            wants_scores: false,
            is_intro_over: false,
            keeps_records: rules.script.contains(CAMPAIGN) || rules.server.is_some(),
            kept_at: None,
            is_over: false,
            landmarks,
            players,
            record: rules.record.clone(),
            opponent: rules.opponent.clone(),
            author_run: rules.track.author_run.clone(),
            author_time: 0,
            track: rules.track.uid.clone(),
            screens: rules.screens,
            is_loaded: false,
            is_spectating: false,
            watched: None,
        }
    }
}

impl Playground {
    /// The record of the player at this computer.
    pub fn first_player(&self) -> Option<u32> {
        self.players.first().map(|player| player.record)
    }

    /// Whose car is on the screen.
    fn shown_player(&self) -> Option<&Player> {
        let is_watched =
            |player: &&Player| player.rival.as_ref().is_some_and(|rival| Some(rival.number) == self.watched);
        self.players.iter().find(is_watched).filter(|_| self.is_spectating)
    }

    /// The best time on the track of the race.
    pub fn best_time(&self, map: &str) -> Option<i32> {
        self.record.as_ref().filter(|_| map == self.track)?.times.last().copied()
    }
}

fn landmark_record(world: &mut World, landmark: &Landmark) -> Value {
    use LandmarkKind::{Checkpoint, Finish, LinkedCheckpoint, Multilap, Start};
    let kind = landmark.kind;
    let position = Value::Vec3(landmark.position);
    let spawn = match kind {
        Start | Multilap => world.record("CMapSpawn", []),
        _ => Value::Null,
    };
    let waypoint = match kind {
        Start => Value::Null,
        _ => world.record(
            "CMapWaypoint",
            [("IsFinish", Value::Bool(kind == Finish)), ("IsMultiLap", Value::Bool(kind == Multilap))],
        ),
    };
    let tag = match kind {
        Start => "Spawn",
        Checkpoint => "Checkpoint",
        LinkedCheckpoint => "LinkedCheckpoint",
        Finish => "Goal",
        Multilap => "StartFinish",
    };
    world.record(
        "CSmMapLandmark",
        [
            ("Tag", tag.into()),
            ("Order", Value::Integer(landmark.group)),
            ("Position", position),
            ("PlayerSpawn", spawn),
            ("Waypoint", waypoint),
            ("Sector", Value::Null),
        ],
    )
}

/// The race goes on on another track.
pub fn change_track(world: &mut World, rules: &Rules) {
    let landmarks = fill_track(world, rules);
    let Some(playground) = &mut world.playground else { return };
    (playground.landmarks, playground.track) = (landmarks, rules.track.uid.clone());
    (playground.record, playground.opponent) = (rules.record.clone(), rules.opponent.clone());
    playground.author_run = rules.track.author_run.clone();
    (playground.is_loaded, playground.is_over) = (true, false);
    (playground.is_intro_over, playground.is_menu_open) = (false, false);
}

/// The track that the rules know.
pub fn map(world: &World) -> Option<Object> {
    world.field(*world.managers.get("Mode")?, "Map").object()
}

/// The clones as they are written in the map.
pub fn clone_starts(author: &AuthorRun) -> Value {
    const PRECISION: f32 = 1_000_000.0;
    let start = |clone: &CloneStart| Value::Int2([clone.offset, (PRECISION / clone.speed).round() as i32]);
    Value::list(author.clones.iter().map(start).collect())
}

pub fn laps(world: &World) -> Laps {
    let Some(mode) = world.managers.get("Mode") else { return Laps::OfTrack };
    if &*world.field(*mode, "CheckpointBehaviour").text() == "InfiniteLaps" {
        return Laps::Endless;
    }
    match world.field(*mode, "LapCountOverride").integer() {
        Ok(count @ 1..) => Laps::Count(count as u32),
        _ => Laps::OfTrack,
    }
}

pub fn podium(world: &World) -> Option<Vec<usize>> {
    let sequence = world.field(*world.managers.get("UIAll")?, "UISequence").text();
    (&*sequence == "Podium").then(|| ranking(world))
}

/// Everybody from the first to the last, by what the rules count.
fn ranking(world: &World) -> Vec<usize> {
    let Some(playground) = &world.playground else { return Vec::new() };
    let criterion = world.managers.get("Mode").map(|mode| world.field(*mode, "SortCriterion").text());
    let criterion = criterion.unwrap_or_default();
    // The smaller, the better, and without a time after all the others.
    let rank = |score: u32| {
        let number = |name: &str| world.field(score, name).integer().unwrap_or_default();
        let time = |list: &str| match world.field(score, list).items().last() {
            Some(time) => time.integer().unwrap_or(i32::MAX),
            None => i32::MAX,
        };
        match &*criterion {
            "BestRace" => time("BestRaceTimes"),
            "BestLap" => time("BestLapTimes"),
            "PrevRace" => time("PrevRaceTimes"),
            "RoundPoints" => -number("RoundPoints"),
            "Respawns" => number("NbRespawnsRequested"),
            _ => -number("Points"),
        }
    };
    let mut order: Vec<usize> = (0..playground.players.len()).collect();
    order.sort_by_key(|&player| rank(playground.players[player].score));
    order
}

/// Tell the scripts about the track, and return its landmarks.
fn fill_track(world: &mut World, rules: &Rules) -> Vec<Value> {
    let track = &rules.track;
    world.set_manager("Mode", &[("NextMapIndex", Value::Integer(rules.has_next.into()))]);
    let [bronze, silver, gold, author] = track.medals;
    world.learn_medals(Some(&track.uid), track.medals);
    let text = |text: &str| Value::from(text);
    let facts = [
        ("MapUid", text(&track.uid)),
        ("Name", text(&track.name)),
        ("MapName", text(&track.name)),
        ("FileName", text(&track.file)),
        ("AuthorLogin", text(&track.author)),
        ("AuthorNickName", text(&track.author_name)),
        ("Comments", text(&track.comments)),
        ("CollectionName", text(&track.environment)),
        ("DecorationName", "".into()),
        ("CopperPrice", Value::Integer(0)),
        ("MapType", "TrackMania\\TM_Race".into()),
        ("MapStyle", "".into()),
        ("TMObjective_AuthorTime", Value::Integer(author)),
        ("TMObjective_GoldTime", Value::Integer(gold)),
        ("TMObjective_SilverTime", Value::Integer(silver)),
        ("TMObjective_BronzeTime", Value::Integer(bronze)),
        ("TMObjective_IsLapRace", Value::Bool(track.laps.is_some())),
        ("TMObjective_NbLaps", Value::Integer(track.laps.unwrap_or(1))),
        ("TMObjective_NbClones", Value::Integer(0)),
    ];
    let info = world.record("CMapInfo", facts.clone());
    let map = world.record("CMap", facts);
    if let Some(map) = map.object() {
        world.set_field(map.id, "MapInfo", info.clone());
        world.set_field(map.id, "Id", text(&track.uid));
    }
    for owner in ["Mode", "App", "Playground"] {
        world.set_manager(
            owner,
            &[("Map", map.clone()), ("MapList", Value::list(vec![info.clone()])), ("MapInfo", info.clone())],
        );
    }
    track.landmarks.iter().map(|landmark| landmark_record(world, landmark)).collect()
}

fn fill_managers(world: &mut World, own_server: Option<&Server>) {
    let server_name = own_server.map_or("", |server| server.name.as_str());
    let teams = [("Blue", [0., 0.2, 1.]), ("Red", [1., 0., 0.])].map(|(name, color)| {
        world.record(
            "CTeam",
            [
                ("Name", name.into()),
                ("ColorizedName", name.into()),
                ("ColorPrimary", Value::Vec3(color)),
                ("ColorSecondary", Value::Vec3(color)),
                ("ClubLinkUrl", "".into()),
            ],
        )
    });
    let teams = Value::list(teams.into());
    for owner in ["Mode", "App", "Playground"] {
        world.set_manager(owner, &[("Teams", teams.clone())]);
    }
    let server = world.record(
        "CServerInfo",
        [
            ("ServerLogin", "".into()),
            ("ServerName", server_name.into()),
            ("ModeName", "".into()),
            ("MaxPlayerCount", Value::Integer(1)),
            ("IsMapDownloadAllowed", Value::Bool(false)),
        ],
    );
    let nothing_yet = no_items();
    let ladder = world.record("CLadder", []);
    world.set_manager(
        "Mode",
        &[
            ("StartTime", Value::Integer(NO_TIME)),
            ("EndTime", Value::Integer(NO_TIME)),
            ("CutOffTimeLimit", Value::Integer(NO_TIME)),
            ("ServerShutdownRequested", Value::Bool(false)),
            ("MatchEndRequested", Value::Bool(false)),
            ("ServerModeName", "".into()),
            ("Scores_SortCriteria", Value::enumeration("ESmScoreSortOrder::BestRace")),
            ("ClientManiaAppUrl", "".into()),
            ("ClientUserPersistentKeys", "".into()),
            ("MapPlayerModelName", "CarSport".into()),
            ("ServerLogin", "".into()),
            ("ServerInfo", server.clone()),
            ("ModeStatusMessage", "".into()),
            ("Ladder", ladder),
            ("ForceMaxOpponents", Value::Integer(0)),
            ("LobbyServer", Value::Null),
            ("ServerAdmin", Value::Null),
            ("ClanScores", nothing_yet.clone()),
            ("Ladder_RequestInProgress", Value::Bool(false)),
        ],
    );
    world.set_manager(
        "App",
        &[
            ("CurrentServerInfo", server.clone()),
            ("HoldLoadingScreen", Value::Bool(false)),
            ("SettingsUpdateDone", Value::Bool(true)),
            ("CurrentServerModeName", "".into()),
            ("UseClans", Value::Bool(false)),
            ("UseForcedClans", Value::Bool(false)),
        ],
    );
    world.set_manager(
        "Playground",
        &[
            ("ServerInfo", server),
            ("Vote", Value::Null),
            ("IsLoadingScreen", Value::Bool(false)),
            ("IsServerOrSolo", Value::Bool(own_server.is_none_or(|server| server.is_own))),
            ("Request_IsInProgress", Value::Bool(false)),
            ("Request_Success", Value::Bool(false)),
            // Tracks are chosen one after another, so the server has no list of them.
            ("MapList_IsInProgress", Value::Bool(false)),
            ("MapList_MapUids", no_items()),
            ("Vote_CanVote", Value::Bool(false)),
            ("Vote_Question", "".into()),
            ("UseClans", Value::Bool(false)),
            ("UseForcedClans", Value::Bool(false)),
        ],
    );
    world.set_manager("XmlRpc", &[("PendingEvents", nothing_yet), ("CallbackMode", Value::Null)]);
    world.set_manager("UIManager", &[("HoldLoadingScreen", Value::Bool(false))]);
    world.set_manager(
        "UIAll",
        &[("UISequence", none_of("EUISequence")), ("SpectatorForceCameraType", Value::Integer(-1))],
    );
}

fn none_of(kind: &str) -> Value {
    Value::enumeration(&format!("{kind}::None"))
}

impl Player {
    fn new(world: &mut World, seat: usize, driver: &Driver) -> Self {
        let user = match world.manager("LocalUser") {
            // The first one is who plays the game.
            Value::Object(local)
                if !world.records.values().any(|record| record.class.as_str() == "CSmPlayer") =>
            {
                Value::Object(local)
            }
            _ => world.record("CUser", []),
        };
        if let Some(user) = user.object() {
            let facts = [
                ("Name", Value::from(driver.name.as_str())),
                ("DisplayName", driver.name.as_str().into()),
                ("Login", format!("player{}", user.id).into()),
                ("WebServicesUserId", driver.account.as_str().into()),
                ("IsFakeUser", Value::Bool(false)),
                ("IsFirstPartyDisplayName", Value::Bool(false)),
                ("Language", "en".into()),
                ("ClubTag", driver.club_tag.as_str().into()),
                ("ClubLink", "".into()),
                ("Color", Value::Vec3([1.; 3])),
                ("Echelon", Value::enumeration("EEchelon::None")),
                ("LadderPoints", Value::Real(0.)),
                ("LadderRank", Value::Integer(0)),
                ("AlliesConnected", no_items()),
            ];
            for (name, value) in facts {
                world.set_field(user.id, name, value);
            }
            world.set_zone(user.id, &driver.zone);
        }
        let score = world.record(
            "CSmScore",
            [
                ("User", user.clone()),
                ("Points", Value::Integer(0)),
                ("RoundPoints", Value::Integer(0)),
                ("TeamNum", Value::Integer(0)),
                ("NbRespawnsRequested", Value::Integer(0)),
                ("BestRaceNbRespawns", Value::Integer(0)),
                ("BestRaceTimes", no_items()),
                ("BestLapTimes", no_items()),
                ("PrevRaceTimes", no_items()),
                ("PrevLapTimes", no_items()),
            ],
        );
        let ui = world.record("CUIConfig", [("UISequence", none_of("EUISequence"))]);
        let record = world.record(
            "CSmPlayer",
            [
                ("User", user),
                ("Score", score.clone()),
                ("SpawnStatus", Value::enumeration("ESpawnStatus::NotSpawned")),
                ("StartTime", Value::Integer(0)),
                ("RaceWaypointTimes", no_items()),
                ("LapWaypointTimes", no_items()),
                ("CurrentLapWaypointTimes", no_items()),
                ("CurrentLapNumber", Value::Integer(0)),
                ("CurrentRaceTime", Value::Integer(0)),
                ("Speed", Value::Real(0.)),
                ("Position", Value::Vec3([0.; 3])),
                ("RequestsSpectate", Value::Bool(false)),
                ("CurrentClan", Value::Integer(0)),
                ("RequestedClan", Value::Integer(0)),
                ("ArmorMax", Value::Integer(100)),
                ("ForceModelId", Value::Ident(0)),
                ("Dossard_Color", Value::Vec3([1.; 3])),
                ("Dossard_Number", "".into()),
                ("Dossard_Trigram", "".into()),
                ("IsEntityStateAvailable", Value::Bool(true)),
            ],
        );
        let id = |value: Value| value.object().map_or(0, |object| object.id);
        // The pages without a part of the screen belong to the first one.
        let client = if seat == 0 { world.manager("ClientUI") } else { world.record("CUIConfig", []) };
        Self { record: id(record), score: id(score), ui: id(ui), client: id(client), rival: None }
    }
}

/// What everybody in a race finds by its name.
pub fn context(world: &mut World, object: Object, name: &str) -> Option<Value> {
    let playground = world.playground.as_ref()?;
    let objects = |ids: Vec<u32>| Value::list(ids.into_iter().map(|id| world.object(id)).collect());
    let is_mode = object.class.as_str() == "CSmMode";
    let watches = |player: &Player| world.field(player.record, "RequestsSpectate").is_true();
    let first = |player: Option<&Player>| player.map_or(Value::Null, |player| world.object(player.record));
    Some(match name {
        "PendingEvents" if is_mode => Value::list(playground.mode_events.iter().cloned().collect()),
        "Players" | "Spectators" if is_mode => {
            let wanted = playground.players.iter().filter(|player| watches(player) == (name == "Spectators"));
            objects(wanted.map(|player| player.record).collect())
        }
        "IsSpectator" | "IsSpectatorClient" => Value::Bool(playground.is_spectating),
        "GUIPlayer" if playground.is_spectating => first(playground.shown_player()),
        "Players" | "AllPlayers" => objects(playground.players.iter().map(|player| player.record).collect()),
        "Scores" => {
            objects(ranking(world).into_iter().map(|player| playground.players[player].score).collect())
        }
        "Users" => {
            let user = |player: &Player| world.field(player.record, "User");
            Value::list(playground.players.iter().map(user).collect())
        }
        "PlayersNbAlive" | "PlayersNbDead" => {
            let is_waiting =
                |player: &&Player| *world.field(player.record, "SpawnStatus").text() == *"NotSpawned";
            let waiting = playground.players.iter().filter(is_waiting).count();
            let count = if name == "PlayersNbDead" { waiting } else { playground.players.len() - waiting };
            Value::Integer(count as i32)
        }
        "PlayersWaiting" => no_items(),
        "MapLandmarks" => Value::list(playground.landmarks.clone()),
        "MapLoaded" => Value::Bool(playground.is_loaded),
        "GameTime" | "ArenaNow" => Value::Integer(world.now),
        "InputPlayer" | "GUIPlayer" => first(playground.players.get(seat(world, object))),
        "UI" if playground.screens > 1 && world.layer(object.id).is_some_and(|layer| layer.screen == 0) => {
            world.manager("CommonUI")
        }
        "UI" | "ClientUI" => playground
            .players
            .get(seat(world, object))
            .map_or(Value::Null, |player| world.object(player.client)),
        "UIManager" | "GhostMgr" | "Playground" | "XmlRpc" => world.manager(name),
        "SplitScreenNum" => Value::Integer(world.layer(object.id).map_or(0, |layer| layer.screen) as i32),
        "SplitScreenCount" => Value::Integer(playground.screens.max(1) as i32),
        "IsInGameMenuDisplayed" => Value::Bool(playground.is_menu_open),
        _ => return None,
    })
}

/// What an object of a race has that is worked out when a script looks.
pub fn get(world: &mut World, object: Object, name: &str) -> Option<Value> {
    let playground = world.playground.as_ref()?;
    match (object.class.as_str(), name) {
        ("CUIConfigMgr", "UIAll") => Some(world.manager("UIAll")),
        ("CUIConfigMgr", "UI") => {
            let interfaces = playground.players.iter().map(|player| world.object(player.ui)).collect();
            Some(Value::list(interfaces))
        }
        ("CUIConfigMgr", "PendingEvents") => {
            Some(Value::list(playground.ui_events.iter().cloned().collect()))
        }
        ("CUIConfigMgr", "UILayers" | "UIReplayLayers") => Some(no_items()),
        ("CUIConfigMgr", "UISequenceMaxDuration") => Some(Value::Integer(i32::MAX)),
        ("CUIConfig", "UISequenceIsCompleted") => Some(Value::Bool(playground.is_intro_over)),
        ("CUIConfig", _) => Some(interface_value(world, object, name)),
        ("CSmArenaClient", _) => context(world, object, name),
        ("CDataFileMgr", "Ghosts") => Some(world.records_of("CGhost")),
        _ => None,
    }
}

/// Whose part of the screen a page is on. Those for everybody are the first player's.
fn seat(world: &World, page: Object) -> usize {
    world.layer(page.id).map_or(0, |layer| layer.screen.saturating_sub(1))
}

/// Whether the table with everybody's times is on a part of the screen, counted from one.
pub fn shows_scores(world: &World, screen: usize) -> bool {
    let Some(playground) = &world.playground else { return false };
    let Some(player) = playground.players.get(screen.saturating_sub(1)) else { return false };
    let said = |id: u32| world.field(id, "ScoreTableVisibility").text();
    let everybody = world.managers.get("UIAll").copied().unwrap_or_default();
    let visibility =
        [player.ui, everybody].map(said).into_iter().find(|said| !said.is_empty() && &**said != "None");
    match visibility.as_deref() {
        Some("ForcedVisible") => true,
        Some("ForcedHidden") => false,
        _ => playground.wants_scores,
    }
}

pub fn hides_chat(world: &World) -> bool {
    let client = world.playground.as_ref().and_then(|playground| playground.players.first());
    let client = client.and_then(|player| world.object(player.client).object());
    client.is_some_and(|client| interface_value(world, client, "OverlayHideChat").is_true())
}

/// What a player sees: what their own script says, else what the rules say for them, else for everyone.
fn interface_value(world: &World, object: Object, name: &str) -> Value {
    let owned = |id: u32| world.records.get(&id).and_then(|record| record.field(name)).cloned();
    let is_said = |value: &Value| !matches!(value, Value::Null) && *value.text() != *"None";
    let mut players = world.playground.iter().flat_map(|playground| &playground.players);
    let player = players.find(|player| player.client == object.id);
    if player.is_some() || world.managers.get("CommonUI") == Some(&object.id) {
        let sources = [player.map(|player| player.ui), world.managers.get("UIAll").copied()];
        if let Some(value) = sources.into_iter().flatten().filter_map(owned).find(is_said) {
            return value;
        }
    }
    match name {
        "UISequence" => none_of("EUISequence"),
        "UIStatus" => none_of("EUIStatus"),
        "ScoreTableVisibility" | "SmallScoreTableVisibility" => none_of("EVisibility"),
        "CountdownEndTime" => Value::Integer(NO_TIME),
        "SpectatorForceCameraType" => Value::Integer(NO_TIME),
        "Markers" | "UILayers" => no_items(),
        "StatusMessage" | "BigMessage" => "".into(),
        _ => Value::Bool(false),
    }
}

/// Do what a script asks of a race. Nothing comes back for what has nothing to do with one.
pub fn call(world: &mut World, object: Object, name: &str, arguments: &[Value]) -> Result<Option<Value>> {
    if world.playground.is_none() {
        return Ok(None);
    }
    Ok(match object.class.as_str() {
        "CSmMode" => call_mode(world, name, arguments)?,
        "CUIConfigMgr" => match name {
            "GetUI" => {
                let owner = id_of(arguments.first());
                let players = world.playground.iter().flat_map(|playground| &playground.players);
                let found = players.into_iter().find(|player| {
                    player.record == owner
                        || player.score == owner
                        || id_of(Some(&world.field(player.record, "User"))) == owner
                });
                Some(found.map_or(Value::Null, |player| world.object(player.ui)))
            }
            _ => Some(Value::Null),
        },
        "CUIConfig" => {
            match name {
                "Spectator_SetForcedTarget_Ghost" => {
                    let shown = id_of(arguments.first());
                    order(world, Order::Follow(Some(shown)));
                }
                "Spectator_SetForcedTarget_Clear" => order(world, Order::Follow(None)),
                "SendChat" => {
                    let text = arguments.first().map(Value::text).unwrap_or_default();
                    order(world, Order::Chat(text.to_string()));
                }
                _ => {}
            }
            Some(Value::Null)
        }
        "CGhostManager" => Some(call_ghosts(world, name, arguments)?),
        "CXmlRpc" | "CLadder" | "CSmPlayer" => Some(Value::Null),
        "CDataFileMgr" | "CScoreMgr" => call_files(world, name, arguments),
        PAGE if name == "SetSpectateTarget" => {
            let login = arguments.first().map(Value::text).unwrap_or_default();
            let driver = seat(world, object);
            let players = world.playground.iter().flat_map(|playground| &playground.players);
            let has_login = |player: &Player| {
                world.field(id_of(Some(&world.field(player.record, "User"))), "Login").text() == login
            };
            let Some(other) = players.into_iter().position(has_login) else { return Ok(Some(Value::Null)) };
            order(world, Order::Watch { driver, other });
            if let Some(playground) = &mut world.playground
                && let Some(rival) = &playground.players[other].rival
            {
                playground.watched = Some(rival.number);
            }
            Some(Value::Null)
        }
        "CSmArenaClient" => Some(match name {
            // The camera only ever follows one car.
            "GetSpectatorCameraType" if is_watching(world) => {
                Value::enumeration("ESpectatorCameraType::Follow")
            }
            "GetSpectatorTargetType" if is_watching(world) => {
                Value::enumeration("ESpectatorTargetType::Single")
            }
            "GetSpectatorCameraType" => Value::enumeration("ESpectatorCameraType::Replay"),
            "SetWantedSpectatorCameraType" | "MapList_Request" => Value::Null,
            "GetSpectatorTargetType" => Value::enumeration("ESpectatorTargetType::None"),
            // On a server the last run can be saved until the next one begins.
            "SaveReplay" => {
                let player = world.playground.as_ref().and_then(|playground| playground.players.first());
                let has_finished =
                    player.is_some_and(|player| world.field(player.record, "HasFinishedRace").is_true());
                if has_finished {
                    let file = arguments.first().map(|file| file.text().to_string()).unwrap_or_default();
                    order(world, Order::SaveReplay { source: Source::Record, file, task: 0 });
                }
                Value::Bool(has_finished)
            }
            _ if name.starts_with("Request") => {
                let decides = world.field(object.id, "IsServerOrSolo").is_true();
                let wanted = match name {
                    "RequestNextMap" if decides => Some(Order::ChooseTrack),
                    "RequestRestartMap" if decides => Some(Order::RestartTrack),
                    // The servers don't hold votes.
                    _ => None,
                };
                world.set_field(object.id, "Request_Success", Value::Bool(wanted.is_some()));
                wanted.into_iter().for_each(|wanted| order(world, wanted));
                Value::Null
            }
            _ => world.miss(format!("CSmArenaClient.{name}()")),
        }),
        _ => None,
    })
}

fn is_watching(world: &World) -> bool {
    world.playground.as_ref().is_some_and(|playground| playground.shown_player().is_some())
}

/// The rules and the pages each have an object for what a player sees, but share what they tie to it.
pub fn keeper(world: &World, object: Object) -> Object {
    if object.class.as_str() != "CUIConfig" {
        return object;
    }
    let mut players = world.playground.iter().flat_map(|playground| &playground.players);
    let player = players.find(|player| player.client == object.id);
    player.and_then(|player| world.object(player.ui).object()).unwrap_or(object)
}

fn order(world: &mut World, order: Order) {
    if let Some(playground) = &mut world.playground {
        playground.orders.push(order);
    }
}

/// The number of the player that a record belongs to.
fn driver(world: &World, player: Option<&Value>) -> Option<usize> {
    let id = id_of(player);
    world.playground.as_ref()?.players.iter().position(|player| player.record == id)
}

fn call_mode(world: &mut World, name: &str, arguments: &[Value]) -> Result<Option<Value>> {
    let id = id_of(arguments.first());
    let number = |at: usize| arguments.get(at).map_or(Ok(0), Value::integer);
    let field = |world: &World, from: &str| world.field(id, from);
    match name {
        "RequestLoadMap" | "RequestUnloadMap" => {
            let Some(playground) = &mut world.playground else { return Ok(None) };
            playground.is_loaded = name == "RequestLoadMap" && !playground.is_over;
            if name == "RequestUnloadMap" {
                playground.is_over = true;
            } else if playground.is_over {
                playground.orders.push(Order::NextTrack);
            }
        }
        "SpawnPlayer" => {
            let start = number(4)?;
            world.set_field(id, "StartTime", Value::Integer(start));
            world.set_field(id, "CurrentClan", Value::Integer(number(1)?));
            world.set_field(id, "SpawnStatus", Value::enumeration("ESpawnStatus::Spawning"));
            world.set_field(id, "CurrentLapNumber", Value::Integer(0));
            world.set_field(id, "HasFinishedRace", Value::Bool(false));
            if let Some(driver) = driver(world, arguments.first()) {
                order(world, Order::Spawn { driver, start });
            }
        }
        "UnspawnPlayer" => {
            world.set_field(id, "SpawnStatus", Value::enumeration("ESpawnStatus::NotSpawned"));
            if let Some(driver) = driver(world, arguments.first()) {
                order(world, Order::Unspawn { driver });
            }
        }
        "RespawnPlayer" => {
            if let Some(driver) = driver(world, arguments.first()) {
                order(world, Order::Respawn { driver });
            }
        }
        "PassOn" | "Discard" => {
            let name = if name == "PassOn" { "HasBeenPassed" } else { "HasBeenDiscarded" };
            world.set_field(id, name, Value::Bool(true));
        }
        "Player_AddWaypointTime" | "Player_SetFinishTime" => {
            for list in ["RaceWaypointTimes", "LapWaypointTimes", "CurrentLapWaypointTimes"] {
                let mut times = field(world, list).items();
                times.push(Value::Integer(number(1)?));
                world.set_field(id, list, Value::list(times));
            }
        }
        "Player_RemoveLastWaypointTime" => {
            for list in ["RaceWaypointTimes", "LapWaypointTimes", "CurrentLapWaypointTimes"] {
                let mut times = field(world, list).items();
                times.pop();
                world.set_field(id, list, Value::list(times));
            }
        }
        "Player_ClearRaceWaypointTimes" | "Player_ClearLapWaypointTimes" => {
            if name == "Player_ClearRaceWaypointTimes" {
                world.set_field(id, "RaceWaypointTimes", no_items());
            }
            world.set_field(id, "LapWaypointTimes", no_items());
            world.set_field(id, "CurrentLapWaypointTimes", no_items());
        }
        _ if name.starts_with("Player_SetPlayer") => {
            let times =
                field(world, if name.contains("Lap") { "LapWaypointTimes" } else { "RaceWaypointTimes" });
            let score = id_of(Some(&field(world, "Score")));
            let list = name.rsplit("AsScore").next().unwrap_or_default();
            world.set_field(score, &format!("{list}Times"), times);
        }
        "Ghost_GetTimeClosestToPlayer" => {
            let time = world.playground.as_ref().map_or(0, |playground| playground.author_time);
            return Ok(Some(Value::Integer(time)));
        }
        "Ghost_RetrieveFromPlayer" => {
            let Some(driver) = driver(world, arguments.first()) else { return Ok(Some(Value::Null)) };
            let run = field(world, "RaceWaypointTimes");
            let user = id_of(Some(&field(world, "User")));
            let ghost = ghost(world, "", run);
            let ghost_id = id_of(Some(&ghost));
            world.set_field(ghost_id, "Source", Value::Integer(ghost_id as i32));
            world.set_field(ghost_id, "Nickname", world.field(user, "Name"));
            order(world, Order::Keep { driver, ghost: ghost_id });
            return Ok(Some(ghost));
        }
        "Ghost_CopyToScoreBestRaceAndLap" => {
            let result = id_of(Some(&field(world, "Result")));
            let times = world.field(result, "Checkpoints");
            let score = id_of(arguments.get(1));
            world.set_field(score, "BestRaceTimes", times.clone());
            world.set_field(score, "BestLapTimes", times);
        }
        "Score_Clear" => clear_score(world, id),
        "Scores_ClearAll" => {
            let scores: Vec<u32> =
                world.playground.iter().flat_map(|race| &race.players).map(|player| player.score).collect();
            scores.into_iter().for_each(|score| clear_score(world, score));
        }
        "Ghosts_SetStartTime" => {
            let start = number(0)?;
            order(world, Order::StartGhosts((start >= 0).then_some(start)));
        }
        "Scores_SetSortCriteria" => {
            let criterion = arguments.first().cloned().unwrap_or(Value::Null);
            world.set_manager("Mode", &[("SortCriterion", criterion)]);
        }
        "Synchro_AddBarrier" => return Ok(Some(Value::Integer(0))),
        "Synchro_BarrierReached" => return Ok(Some(Value::Bool(true))),
        "Users_SetNbFakeUsers"
        | "GameScene_ResetAll"
        | "SetupGameModeNameCustomDataAndMedalScope"
        | "Ladder_AddPlayer"
        | "Ladder_CancelMatchRequest"
        | "Ladder_OpenMatch_Request"
        | "Ladder_CancelMatch_Request"
        | "Ladder_CloseMatch_Request"
        | "SetClubLogoUrl"
        | "Ladder_OpenMatchRequest"
        | "Ladder_CloseMatchRequest"
        | "Ladder_SetMatchMakingMatchId"
        | "Ladder_EnableChallengeMode"
        | "Ladder_SetResultsVersion"
        | "Ladder_ClearPlayers"
        | "AutoTeamBalance"
        | "SetGameModeNameAndCustomData"
        | "ItemList_Begin"
        | "ItemList_End"
        | "TweakTeamColorsToAvoidHueOverlap"
        | "Ghosts_SetMaxAlpha" => {}
        _ if name.starts_with("SetDecoImageUrl_") => {}
        _ => return Ok(None),
    }
    Ok(Some(Value::Null))
}

fn clear_score(world: &mut World, score: u32) {
    for list in ["BestRaceTimes", "BestLapTimes", "PrevRaceTimes", "PrevLapTimes"] {
        world.set_field(score, list, no_items());
    }
    for count in ["Points", "RoundPoints", "NbRespawnsRequested", "BestRaceNbRespawns"] {
        world.set_field(score, count, Value::Integer(0));
    }
}

/// A ghost for scripts. Where its driving comes from is written into it.
fn ghost(world: &mut World, name: &str, run: Value) -> Value {
    let time = run.items().last().cloned().unwrap_or(Value::Integer(NO_TIME));
    let result = world.record(
        "CTmRaceResultNod",
        [
            ("Time", time),
            ("Checkpoints", run),
            ("NbRespawns", Value::Integer(0)),
            ("Score", Value::Integer(0)),
        ],
    );
    world.record(
        "CGhost",
        [("Result", result), ("Nickname", name.into()), ("Trigram", "".into()), ("Source", Value::Null)],
    )
}

fn source(world: &World, ghost: Option<&Value>) -> Source {
    match world.field(id_of(ghost), "Source") {
        Value::Integer(kept) => Source::Drive(kept as u32),
        Value::Text(_) => Source::Opponent,
        _ => Source::Record,
    }
}

fn call_ghosts(world: &mut World, name: &str, arguments: &[Value]) -> Result<Value> {
    Ok(match name {
        "Ghost_Add" => {
            let source = source(world, arguments.first());
            let shown = world.new_id();
            let ghost = id_of(arguments.first());
            let said = |name: &str| translated(&world.field(ghost, name).text()).to_string();
            let label = Label { name: said("Nickname"), trigram: said("Trigram") };
            order(world, Order::AddGhost { shown, source, label });
            Value::Ident(shown)
        }
        "Ghost_Remove" => {
            let shown = id_of(arguments.first());
            order(world, Order::RemoveGhost { shown });
            Value::Null
        }
        // The second car that waits at each checkpoint is only for a few modes.
        "Ghost_AddWaypointSynced" => Value::Ident(0),
        "Ghost_AddPhysicalized" => {
            let shown = world.new_id();
            order(world, Order::AddClone { shown });
            Value::Ident(shown)
        }
        "Ghost_SetDossard" => {
            let shown = id_of(arguments.first());
            let text = arguments.get(1).map(Value::text).unwrap_or_default().to_string();
            let color = if let Some(Value::Vec3(color)) = arguments.get(2) { *color } else { [1.0; 3] };
            order(world, Order::LabelClone { shown, text, color });
            Value::Null
        }
        "Ghost_IsVisible" => Value::Bool(true),
        "Ghost_IsReplayOver" => Value::Bool(false),
        "Ghost_SetMarker" | "Ghosts_SetMaxAlpha" | "Ghost_RemoveAll" => Value::Null,
        _ => world.miss(format!("CGhostManager.{name}()")),
    })
}

fn call_files(world: &mut World, name: &str, arguments: &[Value]) -> Option<Value> {
    let done = |world: &mut World, class: &str, has_succeeded: bool, field: &str, value: Value| {
        let task = tasks::new_task(world, class);
        let id = id_of(Some(&task));
        tasks::finish(world, id, has_succeeded);
        world.set_field(id, field, value);
        task
    };
    Some(match name {
        "Map_GetRecordGhost_v2" => {
            let record = world.playground.as_ref()?.record.clone();
            let has_one = record.is_some();
            let ghost = record.map_or(Value::Null, |run| ghost(world, &run.name, times(&run.times)));
            done(world, "CTaskResult_Ghost", has_one, "Ghost", ghost)
        }
        "Map_SetNewRecord_v2" => {
            let ghost = arguments.last().cloned();
            let result = id_of(Some(&world.field(id_of(ghost.as_ref()), "Result")));
            let run = world.field(result, "Checkpoints").items();
            let run = run.iter().filter_map(|time| time.integer().ok()).collect();
            if let Some(playground) = &mut world.playground {
                playground.record = Some(Run { name: String::new(), times: run });
            }
            let source = source(world, ghost.as_ref());
            order(world, Order::Record { source });
            world.tell_app("RecordUpdated", 0, &[("Ghost", ghost.unwrap_or(Value::Null))]);
            done(world, "CTaskResult", true, "Value", Value::Null)
        }
        // Only the tracks with clones have medals for laps.
        "Map_NadeoServices_GetZenCount" | "Map_NadeoServices_IncrZenCount" => {
            let has_medals = world.playground.as_ref()?.author_run.is_some();
            let map = arguments.get(1).map(Value::text).unwrap_or_default();
            if has_medals && name == "Map_NadeoServices_IncrZenCount" {
                world.outside.count_lap(&map);
            }
            let laps = Value::Integer(world.outside.laps(&map) as i32);
            done(world, "CTaskResult_Natural", has_medals, "Value", laps)
        }
        "Replay_Save" => {
            let task = tasks::new_task(world, "CTaskResult");
            let file = arguments.first().map(|file| file.text().to_string()).unwrap_or_default();
            let source = source(world, arguments.get(2));
            order(world, Order::SaveReplay { source, file, task: id_of(Some(&task)) });
            task
        }
        "Replay_Load" => {
            let opponent = world.playground.as_ref()?.opponent.clone();
            let opponent =
                opponent.filter(|_| arguments.first().is_some_and(|file| *file.text() == *OPPONENT));
            let has_one = opponent.is_some();
            let ghosts = opponent.map(|run| {
                let ghost = ghost(world, &run.name, times(&run.times));
                world.set_field(id_of(Some(&ghost)), "Source", OPPONENT.into());
                ghost
            });
            done(world, "CTaskResult_GhostList", has_one, "Ghosts", Value::list(ghosts.into_iter().collect()))
        }
        "Ghost_Download" => {
            let task = tasks::new_task(world, "CTaskResult_Ghost");
            let address = arguments.last().map(|address| address.text().to_string()).unwrap_or_default();
            order(world, Order::Download { address, task: id_of(Some(&task)) });
            task
        }
        "Ghost_Release" => {
            let ghost = id_of(arguments.first());
            if let Source::Drive(ghost) = source(world, arguments.first()) {
                order(world, Order::Forget { ghost });
            }
            let result = id_of(Some(&world.field(ghost, "Result")));
            world.records.remove(&ghost);
            world.records.remove(&result);
            Value::Null
        }
        // Only the services know what was voted, and there is no asking for it.
        "Map_NadeoServices_GetVote" => "".into(),
        "Map_GetAuthorGhost" => {
            let author = world.playground.as_ref()?.author_run.clone();
            author.map_or(Value::Null, |author| ghost(world, "", times(&author.times)))
        }
        _ => return None,
    })
}

// What the driving tells the scripts.
impl World {
    /// Let the scripts know who else drives on the server, and how they do.
    pub fn follow_rivals(&mut self, rivals: &[Rival]) {
        let Some(playground) = &mut self.playground else { return };
        let is_here = |player: &Player| {
            let number = player.rival.as_ref().map(|rival| rival.number);
            number.is_none_or(|number| rivals.iter().any(|rival| rival.number == number))
        };
        let gone = |player: &Player| player.record;
        let gone: Vec<u32> = playground.players.iter().filter(|player| !is_here(player)).map(gone).collect();
        playground.players.retain(is_here);
        for player in gone {
            let user = self.field(player, "User");
            self.tell_mode(
                "OnPlayerRemoved",
                0,
                &[("Player", Value::Null), ("User", user), ("PlayerWasDisconnected", Value::Bool(true))],
            );
        }
        for rival in rivals {
            self.follow_rival(rival);
        }
        self.follow_watched(rivals);
    }

    /// Watch somebody else when the car on the screen is gone.
    fn follow_watched(&mut self, rivals: &[Rival]) {
        let Some(playground) = &mut self.playground else { return };
        let is_there = |number: u8| rivals.iter().any(|rival| rival.number == number && rival.has_car);
        if playground.is_spectating && !playground.watched.is_some_and(is_there) {
            playground.watched = rivals.iter().find(|rival| rival.has_car).map(|rival| rival.number);
        }
    }

    /// Watch the next one whose car is on the track, or the one before.
    pub fn watch_next(&mut self, goes_back: bool) {
        let Some(playground) = &self.playground else { return };
        let is_driving = |player: &&Player| *self.field(player.record, "SpawnStatus").text() != *"NotSpawned";
        let driving = playground.players.iter().filter(is_driving);
        let numbers: Vec<u8> =
            driving.filter_map(|player| player.rival.as_ref()).map(|rival| rival.number).collect();
        if numbers.is_empty() {
            return;
        }
        let place = numbers.iter().position(|&number| Some(number) == playground.watched);
        let step = if goes_back { numbers.len() - 1 } else { 1 };
        let next = place.map_or(0, |place| (place + step) % numbers.len());
        if let Some(playground) = &mut self.playground {
            playground.watched = Some(numbers[next]);
        }
    }

    /// Take the player's car off the track to watch the others, or let them drive again.
    pub fn spectate(&mut self, is_spectating: bool) {
        let Some(playground) = &mut self.playground else { return };
        playground.is_spectating = is_spectating;
        let Some(player) = playground.players.first().map(|player| player.record) else { return };
        self.leave_seat(player, is_spectating);
    }

    /// The rules give a car to everybody who doesn't watch.
    fn leave_seat(&mut self, player: u32, watches: bool) {
        self.set_field(player, "RequestsSpectate", Value::Bool(watches));
        if watches {
            self.set_field(player, "SpawnStatus", Value::enumeration("ESpawnStatus::NotSpawned"));
        }
    }

    fn set_zone(&mut self, user: u32, zone: &str) {
        let flag = format!("file://ZoneFlags/Path/{zone}");
        self.set_field(user, "ZonePath", zone.into());
        self.set_field(user, "ZoneFlagUrl", flag.as_str().into());
        self.set_field(user, "CountryFlagUrl", flag.as_str().into());
    }

    fn follow_rival(&mut self, rival: &Rival) {
        let is_known =
            |player: &Player| player.rival.as_ref().is_some_and(|known| known.number == rival.number);
        let Some(playground) = &self.playground else { return };
        let Some(seat) = playground.players.iter().position(is_known) else { return self.add_rival(rival) };
        let player = &playground.players[seat];
        let (record, score) = (player.record, player.score);
        let Some(Remote { best, told, .. }) = player.rival else { return };
        let user = id_of(Some(&self.field(record, "User")));
        if *self.field(user, "ZonePath").text() != *rival.zone {
            self.set_zone(user, &rival.zone);
        }
        if self.field(record, "RequestsSpectate").is_true() == rival.has_car {
            self.leave_seat(record, !rival.has_car);
        }
        if rival.times.len() < told {
            for list in ["RaceWaypointTimes", "LapWaypointTimes", "CurrentLapWaypointTimes"] {
                self.set_field(record, list, no_items());
            }
        }
        let told = if rival.times.len() < told { 0 } else { told };
        for (number, &time) in rival.times.iter().enumerate().skip(told) {
            let is_finish = number + 1 == rival.race_length;
            let crossing = if is_finish { Crossing::Finish } else { Crossing::Checkpoint };
            // Which of the checkpoints it was isn't told.
            self.cross(seat, self.first_landmark(is_finish), time, crossing);
        }
        let has_time = |world: &Self| !world.field(score, "BestRaceTimes").items().is_empty();
        // The rules count those that they have seen themselves.
        if rival.best != best && (rival.best.is_none() || !has_time(self)) {
            self.set_field(score, "BestRaceTimes", times(rival.best.as_slice()));
        }
        if let Some(player) = self.playground.as_mut().and_then(|playground| playground.players.get_mut(seat))
        {
            player.rival = Some(Remote { number: rival.number, best: rival.best, told: rival.times.len() });
        }
    }

    fn add_rival(&mut self, rival: &Rival) {
        let account = format!("00000000-0000-0000-0001-{:012}", rival.number);
        let driver = Driver {
            name: rival.name.clone(),
            account,
            club_tag: rival.club_tag.clone(),
            zone: rival.zone.clone(),
        };
        let Some(seat) = self.playground.as_ref().map(|playground| playground.players.len()) else { return };
        let mut player = Player::new(self, seat, &driver);
        self.leave_seat(player.record, !rival.has_car);
        self.set_field(player.score, "BestRaceTimes", times(rival.best.as_slice()));
        // What they passed before is over.
        player.rival = Some(Remote { number: rival.number, best: rival.best, told: rival.times.len() });
        if let Some(playground) = &mut self.playground {
            playground.players.push(player);
        }
        self.tell_mode("OnPlayerAdded", seat, &[]);
    }

    /// The first finish, or the first checkpoint, by its number.
    fn first_landmark(&self, is_finish: bool) -> usize {
        let landmarks = self.playground.iter().flat_map(|playground| &playground.landmarks);
        let is_wanted = |landmark: &Value| {
            let tag = self.field(id_of(Some(landmark)), "Tag").text();
            matches!(&*tag, "Goal" | "StartFinish") == is_finish && &*tag != "Spawn"
        };
        landmarks.into_iter().position(is_wanted).unwrap_or_default()
    }

    /// Let the scripts know what everybody's car does.
    pub fn follow_motion(&mut self, motions: &[Motion]) {
        let Some(playground) = &self.playground else { return };
        let players: Vec<u32> = playground.players.iter().map(|player| player.record).collect();
        for (player, motion) in players.into_iter().zip(motions) {
            self.set_field(player, "Speed", Value::Real(motion.speed / 3.6));
            self.set_field(player, "DisplaySpeed", Value::Integer(motion.speed as i32));
            self.set_field(player, "Position", Value::Vec3(motion.position));
            let is_spawned = *self.field(player, "SpawnStatus").text() != *"NotSpawned";
            let Some(time) = motion.time.filter(|_| is_spawned) else { continue };
            self.follow_clock(player, time);
        }
    }

    /// The race stands still while a menu is open, which its scripts only see as a later start.
    fn follow_clock(&mut self, player: u32, time: i32) {
        /// Smaller differences come from the clocks of the pictures and the race.
        const TOLERANCE: i32 = 40;
        let start = self.field(player, "StartTime").integer().unwrap_or_default();
        if (self.now - start - time).abs() > TOLERANCE {
            self.set_field(player, "StartTime", Value::Integer(self.now - time));
        }
        let status = if time < 0 { "ESpawnStatus::Spawning" } else { "ESpawnStatus::Spawned" };
        self.set_field(player, "SpawnStatus", Value::enumeration(status));
        self.set_field(player, "CurrentRaceTime", Value::Integer(time));
    }

    /// Something happened that the rules decide about.
    pub fn tell_mode(&mut self, kind: &str, driver: usize, facts: &[(&str, Value)]) {
        let Some(playground) = &self.playground else { return };
        let Some(player) = playground.players.get(driver).map(|player| player.record) else { return };
        let event = self.record(
            "CSmModeEvent",
            [
                ("Type", Value::enumeration(&format!("EType::{kind}"))),
                ("Player", self.object(player)),
                ("HasBeenPassed", Value::Bool(false)),
                ("HasBeenDiscarded", Value::Bool(false)),
            ],
        );
        let id = id_of(Some(&event));
        for (name, value) in facts {
            self.set_field(id, name, value.clone());
        }
        if let Some(playground) = &mut self.playground {
            playground.mode_events.push_back(event);
        }
    }

    /// Drop what the rules have heard.
    pub fn forget_race_events(&mut self) {
        let Some(playground) = &mut self.playground else { return };
        let seen: Vec<Value> =
            playground.mode_events.drain(..).chain(playground.ui_events.drain(..)).collect();
        for event in seen {
            self.old_events.push_back((self.now, id_of(Some(&event))));
        }
    }

    /// The script for the pages, once the rules have named it.
    pub fn take_app(&self) -> Option<String> {
        let address = self.field(self.manager("Mode").object()?.id, "ClientManiaAppUrl").text();
        Some(address.strip_prefix("file://Media/")?.to_string())
    }

    pub fn event_kind(&self, event: &Value) -> std::rc::Rc<str> {
        self.field(id_of(Some(event)), "Type").text()
    }

    /// The pages that hear what is pressed. In a race a direction is only for the page that asked for it.
    pub fn listening(&self, is_direction: bool) -> Vec<u32> {
        let seen = self.layers.iter().filter(|layer| self.shows(layer)).map(|layer| layer.id);
        if self.playground.is_none() || !is_direction {
            return seen.collect();
        }
        let priority = |page: u32| self.field(page, "InputPriority").integer().unwrap_or_default();
        let asking: Vec<u32> =
            seen.filter(|page| self.field(*page, "EnableMenuNavigationInputs").is_true()).collect();
        let highest = asking.iter().map(|page| priority(*page)).max();
        asking.into_iter().filter(|page| Some(priority(*page)) == highest).collect()
    }

    /// Whether a page's script can begin. In a race most begin before anybody sees them.
    pub fn may_start(&self, layer: &Layer) -> bool {
        match self.playground {
            Some(_) => layer.is_visible && layer.kind != LayerKind::Sign,
            None => self.shows(layer),
        }
    }

    pub fn finish_download(&mut self, task: u32, downloaded: Option<(u32, &Run)>) {
        tasks::finish(self, task, downloaded.is_some());
        if let Some((number, run)) = downloaded {
            let ghost = ghost(self, &run.name, times(&run.times));
            self.set_field(id_of(Some(&ghost)), "Source", Value::Integer(number as i32));
            self.set_field(task, "Ghost", ghost);
        }
    }

    /// The rules have come to their end.
    pub fn end_race(&mut self) {
        order(self, Order::Leave);
    }

    /// The menu over the race is done with.
    pub fn close_menu(&mut self, result: &str) {
        let Some(playground) = &mut self.playground else { return };
        playground.is_menu_open = false;
        if result.ends_with("Quit") {
            playground.orders.push(Order::Leave);
        }
    }

    pub fn landmark(&self, number: usize) -> Value {
        let playground = self.playground.as_ref();
        playground.and_then(|playground| playground.landmarks.get(number)).cloned().unwrap_or(Value::Null)
    }

    /// A driver crossed a landmark, by its number. This counts it, like the game itself does.
    pub fn cross(&mut self, driver: usize, landmark: usize, time: i32, crossing: Crossing) {
        let players = self.playground.as_ref().map(|playground| &playground.players);
        let Some(player) = players.and_then(|players| players.get(driver)) else { return };
        let (player, score) = (player.record, player.score);
        let numbers = |world: &Self, owner: u32, list: &str| -> Vec<i32> {
            world.field(owner, list).items().iter().filter_map(|time| time.integer().ok()).collect()
        };
        let mut race = numbers(self, player, "RaceWaypointTimes");
        let lap_number = self.field(player, "CurrentLapNumber").integer().unwrap_or_default();
        // The times of a lap stay until the first checkpoint of the next one.
        let is_new_lap = self.field(player, "HasFinishedLap").is_true();
        let mut lap = if is_new_lap { Vec::new() } else { numbers(self, player, "LapWaypointTimes") };
        let lap_start = race.len().checked_sub(lap.len() + 1).and_then(|at| race.get(at)).copied();
        let lap_time = time - lap_start.unwrap_or_default();
        race.push(time);
        lap.push(lap_time);
        let ends_lap = crossing != Crossing::Checkpoint;
        let difference = |world: &Self, list: &str, own: &[i32]| {
            let best = numbers(world, score, list).get(own.len() - 1).copied();
            best.zip(own.last()).map(|(best, own)| own - best)
        };
        let race_gap = difference(self, "BestRaceTimes", &race);
        let lap_gap = difference(self, "BestLapTimes", &lap);
        for (list, times_) in [("RaceWaypointTimes", &race), ("LapWaypointTimes", &lap)] {
            self.set_field(player, list, times(times_));
        }
        self.set_field(player, "CurrentLapWaypointTimes", times(&lap));
        self.set_field(player, "HasFinishedLap", Value::Bool(ends_lap));
        self.set_field(player, "HasFinishedRace", Value::Bool(crossing == Crossing::Finish));
        self.set_field(player, "CurrentLapNumber", Value::Integer(lap_number + i32::from(ends_lap)));
        let landmark = self.landmark(landmark);
        let facts = [
            ("WaypointTime", Value::Integer(time)),
            ("WaypointLapTime", Value::Integer(lap_time)),
            ("Landmark", landmark),
            ("IsNewLap", Value::Bool(crossing == Crossing::Lap)),
            ("IsFinish", Value::Bool(crossing == Crossing::Finish)),
        ];
        self.tell_mode("OnPlayerTriggersWaypoint", driver, &facts);
        let [_, _, _, is_new_lap, is_finish] = facts;
        self.tell_app(
            "OnPlayerTriggerWaypoint",
            driver,
            &[
                is_new_lap,
                is_finish,
                ("RaceWaypointTime", Value::Integer(time)),
                ("LapWaypointTime", Value::Integer(lap_time)),
                ("RaceWaypointCount", Value::Integer(race.len() as i32)),
                ("LapWaypointCount", Value::Integer(lap.len() as i32)),
                ("DiffWithBestRace_IsValid", Value::Bool(race_gap.is_some())),
                ("DiffWithBestRace", Value::Integer(race_gap.unwrap_or_default())),
                ("DiffWithBestLap_IsValid", Value::Bool(lap_gap.is_some())),
                ("DiffWithBestLap", Value::Integer(lap_gap.unwrap_or_default())),
            ],
        );
        if driver == 0 && crossing == Crossing::Finish {
            self.keep_record(race);
        }
    }

    /// Keep a finished run if it is the best, for rules that leave that to the game.
    fn keep_record(&mut self, times: Vec<i32>) {
        let now = self.now;
        let Some(playground) = self.playground.as_mut().filter(|playground| playground.keeps_records) else {
            return;
        };
        playground.kept_at = Some(now + KEEPING);
        let best = playground.record.as_ref().and_then(|record| record.times.last());
        if best.is_some_and(|best| times.last() >= Some(best)) {
            return;
        }
        playground.record = Some(Run { name: String::new(), times });
        order(self, Order::Record { source: Source::Record });
    }

    /// Say that the last record has arrived, which the rules wait for.
    pub fn confirm_record(&mut self) {
        let now = self.now;
        let Some(playground) = &mut self.playground else { return };
        if playground.kept_at.take_if(|time| *time <= now).is_none() {
            return;
        }
        // Scripts only look at the rankings again if the message has the run.
        let run = playground.record.as_ref().map(|record| times(&record.times));
        let ghost = run.map_or(Value::Null, |run| ghost(self, "", run));
        self.tell_app("RecordUpdated", 0, &[("Ghost", ghost)]);
    }

    /// A driver wants back to the last checkpoint, or to give up the run. The rules only say what may be
    /// done, and it is done before they hear of it.
    pub fn ask_respawn(&mut self, driver: usize, gives_up: bool) {
        let players = self.playground.as_ref().map(|playground| &playground.players);
        let Some(player) = players.and_then(|players| players.get(driver)) else { return };
        let (player, score) = (player.record, player.score);
        let mode = self.managers.get("Mode").copied().unwrap_or_default();
        let behaviour = self.field(mode, "RespawnBehaviour").text();
        let is_first = self.field(player, "RaceWaypointTimes").items().is_empty();
        let gives_up = gives_up
            || &*behaviour == "AlwaysGiveUp"
            || (&*behaviour == "GiveUpBeforeFirstCheckpoint" && is_first);
        let ui = self.playground.as_ref().and_then(|playground| playground.players.get(driver));
        let sequence = ui.map(|player| self.field(player.ui, "UISequence").text()).unwrap_or_default();
        let is_driving = *self.field(player, "SpawnStatus").text() == *"Spawned" && &*sequence != "Finish";
        let may_give_up = *self.field(mode, "GiveUpBehaviour").text() == *"GiveUp";
        if is_driving && gives_up && may_give_up {
            self.set_field(player, "SpawnStatus", Value::enumeration("ESpawnStatus::NotSpawned"));
            order(self, Order::Unspawn { driver });
        }
        if is_driving && !gives_up && &*behaviour != "DoNothing" && &*behaviour != "Custom" {
            let count = self.field(score, "NbRespawnsRequested").integer().unwrap_or_default();
            self.set_field(score, "NbRespawnsRequested", Value::Integer(count + 1));
            order(self, Order::Respawn { driver });
        }
        let facts = [("GiveUp", Value::Bool(gives_up)), ("RegressRespawn", Value::Bool(false))];
        self.tell_mode("OnPlayerRequestRespawn", driver, &facts);
    }

    /// The car of a driver was changed by something of the track.
    pub fn show_special(&mut self, driver: usize, special: Special) {
        let kind = Value::enumeration(&format!("GameplaySpecialType::{}", special.kind));
        let strength = format!("GameplayTurboRoulette::TurboRoulette_{}", special.strength);
        let facts = [
            ("GameplaySpecialType", kind),
            ("GameplayTurboRoulette", Value::enumeration(&strength)),
            ("IsBoostUpElseDown", Value::Bool(special.is_up)),
        ];
        self.tell_app("OnPlayerTriggerSpecial", driver, &facts);
    }

    /// Something happened that what a player sees reacts to.
    pub fn tell_app(&mut self, kind: &str, driver: usize, facts: &[(&str, Value)]) {
        let players = self.playground.as_ref().map(|playground| &playground.players);
        let Some(player) = players.and_then(|players| players.get(driver)) else { return };
        let player = self.object(player.record);
        let event = self.record(
            APP_EVENT,
            [("PlaygroundType", Value::enumeration(&format!("Type::{kind}"))), ("Player", player)],
        );
        let id = id_of(Some(&event));
        for (name, value) in facts {
            self.set_field(id, name, value.clone());
        }
        self.app_events.push_back(event);
    }

    /// From what a player sees to the rules.
    pub fn tell_rules(&mut self, name: Value, data: Value) {
        let Some(ui) = self.playground.as_ref().and_then(|playground| playground.players.first()) else {
            return;
        };
        let ui = self.object(ui.ui);
        let event = self.record(
            "CUIConfigEvent",
            [
                ("Type", Value::enumeration("EType::OnLayerCustomEvent")),
                ("UI", ui),
                ("CustomEventType", name),
                ("CustomEventData", data),
            ],
        );
        if let Some(playground) = &mut self.playground {
            playground.ui_events.push_back(event);
        }
    }
}
