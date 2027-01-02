//! Rooms where players drive together. One opens when somebody joins, and closes when nobody is left.
//!
//! The players' programs talk to a room in the way of the game's own servers, where everybody can claim any
//! name. So each gets a ticket from this server first, which is good for one visit under their own name.

use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use gearbox_lan::client::random_account;
use gearbox_lan::server::{self as lan, Known, Server as Host};
use serde_json::{Value, json};

use super::days::{self, Day};
use super::tracks::{HOUR, Kind, now};
use super::{Server, clubs, cups};

/// The names of the game's own rooms, as its scripts know them.
pub const DAILY: &str = "daily";
pub const DAILY_NAME: &str = "Track of the Day";
const SEASON: &str = "officialhard";
/// Plays everything that the owner of the server added, or the season as long as that is nothing.
const ARCADE: &str = "arcade";
const NADEOS: [&str; 2] = ["weekly-shorts", "cup-of-the-week"];
/// The room of each campaign of the server is called this and its number.
const OWN: &str = "campaign-";
/// How links to rooms begin, as the game's own do.
const LINK: &str = "#qjoin=";
const LISTS: &str = "live-services.trackmania.nadeo.live/api/campaign/";

/// How many rooms can be open at once, each with a port of its own.
const MOST_OPEN: u16 = 16;
/// How long a track is played.
const ROUND: Duration = Duration::from_secs(5 * 60);
/// How long a room stays open without anybody.
const PATIENCE: Duration = Duration::from_secs(2 * 60);
/// How soon a ticket has to be used.
const TICKET_LASTS: Duration = Duration::from_secs(60);
/// Longer than anybody's visit.
const VISIT_LASTS: Duration = Duration::from_secs(24 * 60 * 60);
const LOOK_AGAIN: Duration = Duration::from_millis(500);

struct Ticket {
    account: String,
    known: Known,
    since: Instant,
    is_used: bool,
}

type Tickets = Arc<Mutex<HashMap<String, Ticket>>>;

struct Room {
    host: Host,
    tracks: Vec<String>,
    /// Which of them is on, and since when.
    place: usize,
    since: Instant,
    /// How many maps the room has played.
    played: u32,
    /// When somebody was last there.
    busy: Instant,
    /// Of the room with the track of the day.
    day: Option<Day>,
    /// When the cup began that is on.
    cup: Option<u64>,
}

pub struct Rooms {
    packs: PathBuf,
    address: Ipv4Addr,
    /// The first port after the server's own.
    port: u16,
    open: Mutex<BTreeMap<String, Room>>,
    tickets: Tickets,
}

/// What a room is called and plays.
struct Plan {
    name: String,
    tracks: Vec<String>,
    day: Option<Day>,
}

fn plan(server: &Server, room: &str) -> Option<Plan> {
    let campaigns = &server.tracks.campaigns;
    let of = |name: &str, tracks: &[String]| Plan { name: name.into(), tracks: tracks.to_vec(), day: None };
    match room {
        DAILY => {
            let day = days::today(server)?;
            Some(Plan { name: DAILY_NAME.into(), tracks: vec![day.track.clone()], day: Some(day) })
        }
        SEASON => {
            let season = campaigns.iter().find(|campaign| campaign.kind == Kind::Season)?;
            Some(of(&season.name, &season.tracks))
        }
        ARCADE => {
            let own = campaigns.iter().filter(|campaign| campaign.kind == Kind::Own);
            let own: Vec<String> = own.flat_map(|campaign| campaign.tracks.clone()).collect();
            if own.is_empty() { plan(server, SEASON) } else { Some(of("Arcade", &own)) }
        }
        _ if NADEOS.contains(&room) => {
            let list = server.nadeo.as_ref()?.list(&format!("{LISTS}{room}?length=1&offset=0"))?;
            let campaign = &list["campaignList"][0];
            let uids = campaign["playlist"].as_array()?.iter();
            let uids: Vec<String> = uids.filter_map(|track| Some(track["mapUid"].as_str()?.into())).collect();
            Some(of(campaign["name"].as_str().unwrap_or(room), &uids))
        }
        _ => {
            let number: usize = room.strip_prefix(OWN)?.parse().ok()?;
            let campaign = campaigns.get(number)?;
            Some(of(&campaign.name, &campaign.tracks))
        }
    }
}

/// The room of the server's campaign with this number.
pub fn of_campaign(number: usize, kind: Kind) -> String {
    if kind == Kind::Season { SEASON.into() } else { format!("{OWN}{number}") }
}

/// What the scripts want to know about a room of the game's own.
pub fn channel(server: &Server, room: &str) -> Option<Value> {
    let plan = plan(server, room)?;
    let now = now();
    let (count, current) = server.rooms.visitors(room);
    let slot = |[start, end]: [u64; 2], tracks: &[String]| {
        json!({
            "startTimestamp": start,
            "endTimestamp": end,
            "maps": tracks,
            "name": plan.name,
            "currentMap": current.as_ref().filter(|_| !tracks.is_empty()).or(tracks.first()).map_or("", String::as_str),
            "relativeStart": start as i64 - now as i64,
            "relativeEnd": end as i64 - now as i64,
            "mediaUrl": "",
            "roomId": 0,
            "creatorAccountId": "",
            "latestEditorAccountId": "",
        })
    };
    let hour = now / HOUR * HOUR;
    let lasts = plan.day.as_ref().map_or([hour, hour + HOUR], |day| [day.start, day.end]);
    let next = [lasts[1], 2 * lasts[1] - lasts[0]];
    Some(json!({
        "uid": room,
        "name": plan.name,
        "playerCount": count,
        "currentTimeSlot": slot(lasts, &plan.tracks),
        // Which track the next day has is a surprise.
        "nextTimeSlot": slot(next, if plan.day.is_some() { &[] } else { &plan.tracks }),
    }))
}

/// The parts of a day in the schedule of a room, which the scripts call hours but are half as long.
const PARTS_OF_A_DAY: usize = 48;

/// What a room plays at each time of the week, which here is always the same.
pub fn schedule(server: &Server, room: &str) -> Option<Value> {
    let plan = plan(server, room)?;
    let program = json!({ "id": 1, "name": plan.name, "maps": plan.tracks, "mediaUrl": "", "channel": true });
    Some(week_of(&program))
}

fn week_of(program: &Value) -> Value {
    let hours: Vec<Value> =
        (0..PARTS_OF_A_DAY).map(|hour| json!({ "hour": hour, "program": program })).collect();
    let days: Vec<Value> = (0..7).map(|day| json!({ "day": day, "hours": hours })).collect();
    json!({ "days": days })
}

/// The script's request to join a room, which this answers with a link for the player to follow.
pub fn link(server: &Server, address: &str) -> Option<Value> {
    let parts: Vec<&str> = address.split('/').collect();
    let room = match parts[..] {
        ["channel", room, "join"] => room.to_owned(),
        ["club", club, "room", id, "join"] if clubs::is_own(club) => {
            clubs::room_of(server, id.parse().ok()?)?
        }
        _ => return None,
    };
    plan(server, &room)?;
    Some(json!({ "joinLink": format!("{LINK}{room}"), "starting": false }))
}

impl Rooms {
    pub fn new(packs: PathBuf, address: Ipv4Addr, port: u16) -> Self {
        Self { packs, address, port, open: Mutex::default(), tickets: Tickets::default() }
    }

    fn open(&self) -> MutexGuard<'_, BTreeMap<String, Room>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tickets(&self) -> MutexGuard<'_, HashMap<String, Ticket>> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tracks that a room plays.
    pub fn tracks(server: &Server, room: &str) -> Vec<String> {
        plan(server, room).map(|plan| plan.tracks).unwrap_or_default()
    }

    /// How many play in a room, and on which track.
    pub fn visitors(&self, room: &str) -> (usize, Option<String>) {
        let open = self.open();
        let Some(room) = open.get(room) else { return (0, None) };
        (room.host.attendance().visitors.len(), room.tracks.get(room.place).cloned())
    }

    /// Let a player into a room, and tell them where it is and the ticket for it.
    pub fn join(&self, server: &Server, room: &str, account: &str) -> Result<Value> {
        let player = server.store.player(account).context("there is no such player")?;
        let known = Known { club_tag: server.tag_of(&player).into(), name: player.name, zone: player.zone };
        let mut open = self.open();
        if let Some(room) = open.get_mut(room) {
            room.busy = Instant::now();
        } else {
            let plan = plan(server, room).context("there is no such room")?;
            open.insert(room.into(), self.start(server, plan)?);
        }
        let port = open[room].host.port;
        let ticket = random_account();
        let mut tickets = self.tickets();
        tickets.retain(|_, ticket| {
            ticket.since.elapsed() < if ticket.is_used { VISIT_LASTS } else { TICKET_LASTS }
        });
        let visit = Ticket { account: account.into(), known, since: Instant::now(), is_used: false };
        tickets.insert(ticket.clone(), visit);
        Ok(json!({ "port": port, "ticket": ticket }))
    }

    fn start(&self, server: &Server, plan: Plan) -> Result<Room> {
        let (place, map) = read_from(server, &plan.tracks, 0)?;
        let tickets = self.tickets.clone();
        let admit = move |account: &str| {
            let mut tickets = tickets.lock().unwrap_or_else(PoisonError::into_inner);
            let ticket = tickets.get_mut(account)?;
            let is_good = !ticket.is_used && ticket.since.elapsed() < TICKET_LASTS;
            ticket.is_used = true;
            is_good.then(|| ticket.known.clone())
        };
        let room = lan::Room {
            name: plan.name.clone(),
            address: self.address,
            ports: self.port..=self.port.saturating_add(MOST_OPEN - 1),
            admit: Box::new(admit),
        };
        let host = Host::open_room(room, map, self.packs.clone())?;
        println!("The room {} opened on port {}", plan.name, host.port);
        Ok(Room {
            host,
            tracks: plan.tracks,
            place,
            since: Instant::now(),
            played: 1,
            busy: Instant::now(),
            cup: plan.day.as_ref().and_then(|day| cups::current(day, now())),
            day: plan.day,
        })
    }

    /// Look after the rooms, for as long as the server runs.
    pub fn tend(server: &Server) {
        loop {
            std::thread::sleep(LOOK_AGAIN);
            server.rooms.open().retain(|name, room| {
                let goes_on = room.follow(server, name);
                if let Err(error) = &goes_on {
                    eprintln!("the room {name}: {error:#}");
                }
                goes_on.unwrap_or(false)
            });
        }
    }

    /// Whose tickets these are.
    fn account_of(&self, ticket: &str) -> Option<String> {
        self.tickets().get(ticket).map(|ticket| ticket.account.clone())
    }
}

/// The first of these tracks from a place on that can be read, and its file.
fn read_from(server: &Server, tracks: &[String], place: usize) -> Result<(usize, Vec<u8>)> {
    let places = (place..tracks.len()).chain(0..place.min(tracks.len()));
    let mut read = places.filter_map(|place| {
        let track = server.track(&tracks[place])?;
        Some((place, server.tracks.read(&track).ok()?))
    });
    read.next().context("the server has none of the room's tracks")
}

impl Room {
    /// Do what is due. Returns whether the room stays open.
    fn follow(&mut self, server: &Server, name: &str) -> Result<bool> {
        if let Some(error) = self.host.error() {
            ensure!(self.tracks.len() > 1, error);
            // The next visitor begins with a track that may be better.
            eprintln!("the room {name}: {error}");
            return Ok(false);
        }
        let attendance = self.host.attendance();
        if !attendance.visitors.is_empty() {
            self.busy = Instant::now();
        }
        if self.busy.elapsed() > PATIENCE {
            return Ok(false);
        }
        if let Some(start) = self.cup.filter(|_| attendance.map == self.played) {
            for visitor in &attendance.visitors {
                let account = server.rooms.account_of(&visitor.account);
                if let (Some(account), Some(time)) = (account, visitor.best_ms) {
                    server.cups.note(start, &self.tracks[self.place], &account, time);
                }
            }
        }
        if self.day.is_some() {
            return self.follow_day(server, name).map(|()| true);
        }
        if self.tracks.len() > 1 && self.since.elapsed() > ROUND {
            self.play(server, self.place + 1)?;
        }
        Ok(true)
    }

    /// Go on to the next day's track, and begin the cups.
    fn follow_day(&mut self, server: &Server, name: &str) -> Result<()> {
        let now = now();
        let is_over = self.day.as_ref().is_some_and(|day| now >= day.end);
        // The new track may come a little later, so it is only asked for now and then.
        if is_over && self.since.elapsed() > PATIENCE {
            self.since = Instant::now();
            let new = plan(server, name).filter(|plan| plan.day != self.day);
            if let Some(plan) = new {
                (self.tracks, self.day) = (plan.tracks, plan.day);
                self.cup = self.day.as_ref().and_then(|day| cups::current(day, now));
                return self.play(server, 0);
            }
        }
        let cup = self.day.as_ref().and_then(|day| cups::current(day, now));
        let begins = cup.is_some() && cup != self.cup;
        self.cup = cup;
        // Everybody starts the cup without a time.
        if begins { self.play(server, 0) } else { Ok(()) }
    }

    fn play(&mut self, server: &Server, place: usize) -> Result<()> {
        let (place, map) = read_from(server, &self.tracks, place % self.tracks.len())?;
        self.host.play(map);
        self.played += 1;
        (self.place, self.since) = (place, Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::thread;

    use gearbox_gbx::inputs::TickInput;
    use gearbox_lan::client::{Client, Event};
    use gearbox_lan::inputs::{Press, Tick};
    use gearbox_packs::install::Game;

    use super::*;
    use crate::server::check::Referee;
    use crate::server::cups::Cups;
    use crate::server::store::{self, Store};

    #[test]
    fn a_day_has_a_program_for_each_half_hour() {
        let week = week_of(&json!({ "name": "Season" }));
        let days = week["days"].as_array().unwrap();
        assert_eq!(days.len(), 7);
        for day in days {
            assert_eq!(day["hours"].as_array().unwrap().len(), 48);
            assert_eq!(day["hours"][47]["program"]["name"], "Season");
        }
    }
    use crate::server::tracks::Tracks;

    const PORT: u16 = 28_340;
    const LONGEST: Duration = Duration::from_secs(90);
    /// A track that is won by pressing forward.
    const TRACK: &str = "../../tests/golden/maps/pf-364816.Map.Gbx";

    /// Somebody who holds the gas once the race starts.
    struct Guest {
        client: Client,
        start: Option<u32>,
        is_out: bool,
    }

    impl Guest {
        fn join(server: &Server, room: &str, account: &str) -> (Self, String) {
            let way = server.rooms.join(server, room, account).unwrap();
            let ticket = way["ticket"].as_str().unwrap().to_owned();
            (Self::with(server, &way["port"], &ticket), ticket)
        }

        fn with(server: &Server, port: &Value, ticket: &str) -> Self {
            let address = format!("127.0.0.1:{port}");
            let packs = server.rooms.packs.clone();
            let client = Client::join_room(address, "Someone else".into(), ticket.into(), packs);
            Self { client, start: None, is_out: false }
        }

        fn drive(&mut self) {
            for event in self.client.events() {
                match event {
                    Event::Map(_) => self.client.loaded(),
                    Event::Start(start) => self.start = Some(start),
                    Event::Closed(_) => self.is_out = true,
                    _ => {}
                }
            }
            let (Some(start), Some(now)) = (self.start, self.client.now()) else { return };
            let first = ((now - f64::from(start)) / 10.0).floor() as i32 - 30;
            let input = TickInput { steer: 0, gas: true, brake: false };
            let ticks = vec![Tick { input, press: Press::Nothing }; 30];
            self.client.drive(start.wrapping_add_signed(first * 10), ticks);
        }
    }

    fn open(folder: &Path) -> Server {
        let own = folder.join("tracks").join("Forward");
        std::fs::create_dir_all(&own).unwrap();
        let track = Path::new(env!("CARGO_MANIFEST_DIR")).join(TRACK);
        std::fs::copy(track, own.join("Forward.Map.Gbx")).unwrap();
        let game = Game::locate(None).unwrap();
        let packs = Arc::new(game.open().unwrap());
        let tracks = Arc::new(Tracks::open(&packs, folder).unwrap());
        Server {
            rooms: Rooms::new(game.packs, Ipv4Addr::LOCALHOST, PORT),
            cups: Cups::open(folder).unwrap(),
            store: Store::open(folder).unwrap(),
            referee: Referee::new(packs, tracks.clone()),
            tracks,
            password: String::new(),
            club: Default::default(),
            search: None,
            nadeo: None,
        }
    }

    #[test]
    #[ignore = "requires a local Trackmania installation"]
    fn the_fastest_in_the_room_wins_the_cup() {
        let folder = store::tests::folder("rooms");
        let server = open(&folder);
        let [ann, ben] = ["Ann", "Ben"].map(|name| server.store.join(name, "World").unwrap()[0].clone());
        let own = server.tracks.campaigns.iter().position(|campaign| campaign.kind == Kind::Own).unwrap();
        let name = of_campaign(own, Kind::Own);
        let (mut driver, ticket) = Guest::join(&server, &name, &ann);
        let (spectator, _) = Guest::join(&server, &name, &ben);
        let port = json!(server.rooms.open()[&name].host.port);
        server.rooms.open().get_mut(&name).unwrap().cup = Some(HOUR);
        let begin = Instant::now();
        let mut most = 0;
        while server.cups.all().is_empty() && begin.elapsed() < LONGEST {
            driver.drive();
            // Who only looks on has no time.
            spectator.client.events();
            assert!(server.rooms.open().get_mut(&name).unwrap().follow(&server, &name).unwrap());
            most = most.max(server.rooms.visitors(&name).0);
            thread::sleep(Duration::from_millis(10));
        }
        let cups = server.cups.all();
        // A ticket is only good once.
        let mut stranger = Guest::with(&server, &port, &ticket);
        while !stranger.is_out && begin.elapsed() < LONGEST {
            stranger.drive();
            thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_dir_all(&folder).unwrap();
        let ranking = cups.first().map(cups::Cup::ranking).unwrap_or_default();
        println!("{ranking:?} after {:.0} s", begin.elapsed().as_secs_f32());
        assert_eq!(ranking.iter().map(|(account, _)| account).collect::<Vec<_>>(), [&ann]);
        assert_eq!((most, stranger.is_out), (2, true));
    }
}
