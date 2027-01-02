//! A server for others on this network, inside the player.
//!
//! It computes everybody's race from what they press, as the game's own server does.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::ops::RangeInclusive;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use gearbox_engine::{Controls, Savestate, Session};
use gearbox_gbx::Map;
use gearbox_packs::packs::PackSet;
use gearbox_world::{OpenOptions, Prepared};
use rand::RngExt;

use crate::car::{Car, Sighting, write_cars};
use crate::client::is_local;
use crate::inputs::{self, Press, Tick};
use crate::link::{Line, next_datagram};
use crate::message::{self, Game, Player, Seat, Standing, Status};
use crate::packet::{self, Form, Packet, Sequence, Way};
use crate::race_clock::{self, COUNTDOWN_MS, Passed};
use crate::search::{self, PORTS};
use crate::secret::Secret;

/// More cars don't fit into one datagram.
pub const MOST_PLAYERS: usize = 16;
/// The clock starts here, so that no time of a race looks like a time of the clock.
const FIRST_MS: u32 = 1_000_000;
const TICK_MS: u32 = 10;
const GRID_MS: u32 = 100;
const PAUSE: Duration = Duration::from_millis(2);
const TELL_CARS_EVERY: Duration = Duration::from_millis(20);
/// How long to wait for what somebody presses before their car goes on as before.
const LATEST_MS: u32 = 150;
/// How far ahead of the clock a client may be.
const EARLIEST_MS: u32 = 1000;
/// For how long it is told that somebody passed a checkpoint.
const TELL_PASSED_MS: u32 = 1000;
/// How long a car rolls on after the finish.
const OUTRO_MS: u32 = 3000;
/// The longest message to a server, which only ever gets short ones.
const LONGEST_MESSAGE: usize = 1 << 16;
/// How long somebody may take to say who they are.
const JOIN_PATIENCE: Duration = Duration::from_secs(10);
/// How many letters somebody may say at once, and how soon again.
pub const LONGEST_CHAT: usize = 150;
const CHAT_PAUSE: Duration = Duration::from_millis(500);
const LONGEST_ZONE: usize = 100;

enum Order {
    Play(Vec<u8>),
}

/// Says who somebody is by the account that they join with, or nothing to keep them out.
pub type Admit = Box<dyn Fn(&str) -> Option<Known> + Send>;

/// Who somebody in a room is, whatever they say themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    /// The tag of a club that they wear, or nothing.
    pub club_tag: String,
    /// Where they are at home, like `World|Europe|France`.
    pub zone: String,
}

/// A server that somebody else's program looks after.
pub struct Room {
    pub name: String,
    pub address: Ipv4Addr,
    pub ports: RangeInclusive<u16>,
    pub admit: Admit,
}

/// Somebody on a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visitor {
    pub account: String,
    pub best_ms: Option<u32>,
}

/// Who is on a server, and which of the maps that it played since its start their times are from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attendance {
    pub map: u32,
    pub visitors: Vec<Visitor>,
}

/// A server on this computer, until it is dropped.
pub struct Server {
    orders: Sender<Order>,
    errors: Receiver<String>,
    attendance: Arc<Mutex<Attendance>>,
    pub port: u16,
}

impl Server {
    /// Let others join, and play this map.
    pub fn start(name: String, map: Vec<u8>, packs: PathBuf) -> Result<Self> {
        let secret = Secret::of_game(&packs)?;
        let everywhere = |port| listen(Ipv4Addr::UNSPECIFIED, port);
        let (listener, socket) = PORTS.into_iter().find_map(everywhere).context("every port is taken")?;
        let mut hall = Hall::new(listener, socket, name, secret, packs)?;
        hall.prepare(map);
        Self::open(hall)
    }

    /// Open a room for those that it admits, and play this map there.
    pub fn open_room(room: Room, map: Vec<u8>, packs: PathBuf) -> Result<Self> {
        let secret = Secret::of_game(&packs)?;
        let mut ports = room.ports;
        let (listener, socket) =
            ports.find_map(|port| listen(room.address, port)).context("every port is taken")?;
        let mut hall = Hall::new(listener, socket, room.name, secret, packs)?;
        hall.admit = Some(room.admit);
        hall.prepare(map);
        Self::open(hall)
    }

    fn open(mut hall: Hall) -> Result<Self> {
        let port = hall.listener.local_addr()?.port();
        let ((orders, inbox), (reports, errors)) = (channel(), channel());
        let attendance = hall.attendance.clone();
        thread::spawn(move || {
            if let Err(error) = hall.run(&inbox) {
                // The player may be gone already.
                let _ = reports.send(format!("{error:#}"));
            }
        });
        Ok(Self { orders, errors, attendance, port })
    }

    /// Go on to another map with everybody.
    pub fn play(&self, map: Vec<u8>) {
        let _ = self.orders.send(Order::Play(map));
    }

    pub fn attendance(&self) -> Attendance {
        self.attendance.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Why the server stopped, if it did.
    pub fn error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }
}

fn listen(address: Ipv4Addr, port: u16) -> Option<(TcpListener, UdpSocket)> {
    Some((TcpListener::bind((address, port)).ok()?, UdpSocket::bind((address, port)).ok()?))
}

/// A map that everybody plays.
struct Track {
    /// Goes up with each map that was played.
    number: u32,
    uid: String,
    title: String,
    file: Vec<u8>,
    session: Session,
    start: Savestate,
}

/// What building a track takes, away from the thread that answers everybody.
fn build(number: u32, file: Vec<u8>, packs: &Path) -> Result<Track> {
    let map = Map::parse(&file)?;
    let packs = PackSet::open(packs)?;
    let mut session = Prepared::new(&map, &packs)?.open(OpenOptions::default())?;
    session.track_respawns();
    let header = gearbox_gbx::map::MapHeader::read_or_parse(&file)?;
    let uid = header.uid.context("the map has no identifier")?;
    Ok(Track { number, uid, title: header.name.unwrap_or_default(), start: session.save(), session, file })
}

/// Somebody's race.
struct Racer {
    session: Session,
    /// When it starts, by the server's clock.
    start: u32,
    placed: u8,
    pressed: BTreeMap<u32, Tick>,
    last: Tick,
    /// How many times of this race were told.
    told: usize,
    finished: Option<u32>,
}

impl Racer {
    fn new(track: &Track, now: u32) -> Self {
        let mut racer = Self {
            session: track.session.clone(),
            start: 0,
            placed: 0,
            pressed: BTreeMap::new(),
            last: Tick::default(),
            told: 0,
            finished: None,
        };
        racer.place(track, now);
        racer
    }

    /// Put the car at the start, for the next race.
    fn place(&mut self, track: &Track, now: u32) {
        self.session.restore(&track.start);
        self.start = (now + COUNTDOWN_MS).next_multiple_of(GRID_MS);
        self.placed = self.placed.wrapping_add(1);
        self.pressed.clear();
        self.last = Tick::default();
        self.told = 0;
        self.finished = None;
    }

    /// The time of the next tick.
    fn next(&self) -> u32 {
        self.start.wrapping_add_signed(self.session.race_ms())
    }

    fn press(&mut self, first: u32, ticks: &[Tick], now: u32) {
        let wanted = self.next()..now + EARLIEST_MS;
        let times = (0..ticks.len()).map(|place| inputs::tick_time(first, place));
        self.pressed.extend(times.zip(ticks.iter().copied()).filter(|(time, _)| wanted.contains(time)));
    }

    /// Compute up to now, or up to what is known. Returns the times of what was passed.
    fn advance(&mut self, track: &Track, now: u32) -> Vec<u32> {
        let mut passed = Vec::new();
        while self.next() + TICK_MS <= now {
            let time = self.next();
            let tick = match self.pressed.remove(&time) {
                Some(tick) => tick,
                None if now - time < LATEST_MS => break,
                None => Tick { press: Press::Nothing, ..self.last },
            };
            self.last = tick;
            let is_over = self.finished.is_some_and(|finish| time >= self.start + finish + OUTRO_MS);
            if is_over || self.gives_up(tick.press) || !self.step(tick) {
                self.place(track, now);
                break;
            }
            let race = self.session.race();
            let (times, finish) = race.map_or((Vec::new(), None), |race| (race.checkpoints, race.finish));
            passed.extend(times.get(self.told..).into_iter().flatten().filter(|_| self.finished.is_none()));
            self.told = times.len();
            self.finished = self.finished.or(finish);
        }
        passed
    }

    /// Before the first checkpoint a respawn is a new start.
    fn gives_up(&self, press: Press) -> bool {
        let is_early = || self.session.race().is_none_or(|race| race.checkpoints.is_empty());
        let wants = press == Press::Restart || press == Press::Respawn && is_early();
        wants && self.session.race_ms() > 0
    }

    /// Returns whether the car is still there.
    fn step(&mut self, tick: Tick) -> bool {
        let is_racing = self.finished.is_none();
        let pedal = |pressed: bool| f32::from(u8::from(pressed));
        let input = tick.input;
        let controls = Controls {
            steer: f32::from(input.steer) / 127.0,
            gas: pedal(input.gas),
            brake: pedal(input.brake),
        };
        let controls = if is_racing { controls } else { Controls::default() };
        let session = &mut self.session;
        // The engine stops at what it doesn't know yet, which must not stop the others.
        catch_unwind(AssertUnwindSafe(|| {
            if tick.press == Press::Respawn && is_racing && session.race_ms() > 0 {
                session.respawn(false);
            }
            session.step(controls);
        }))
        .is_ok()
    }
}

/// What somebody said, without what could disturb the others, or nothing.
fn clean(text: &str) -> Option<String> {
    let letters: String = text.chars().filter(|letter| !letter.is_control()).take(LONGEST_CHAT).collect();
    Some(letters.trim().to_string()).filter(|text| !text.is_empty())
}

fn is_zone(zone: &str) -> bool {
    let is_in_world = zone.strip_prefix("World").is_some_and(|rest| rest.is_empty() || rest.starts_with('|'));
    is_in_world && zone.len() <= LONGEST_ZONE && !zone.contains(char::is_control)
}

struct Guest {
    line: Line,
    sequence: Sequence,
    came: Instant,
    seat: Seat,
    account: Option<String>,
    /// Who they are for a room.
    known: Option<Known>,
    /// Where their datagrams come from.
    address: Option<SocketAddr>,
    name: Option<String>,
    racer: Option<Racer>,
    /// Whether they watch the others, with their own car off the track.
    is_watching: bool,
    /// What they say about their home, if the server doesn't know better.
    zone: Option<String>,
    spoke: Option<Instant>,
    best_ms: Option<u32>,
    is_gone: bool,
}

impl Guest {
    fn send(&mut self, secret: &Secret, packet: &Packet) {
        let packed = self.sequence.pack(secret, Way::Tcp, packet.form, &packet.body);
        self.is_gone |= self.line.send(&packed).is_err();
    }

    fn throw(&mut self, secret: &Secret, socket: &UdpSocket, packet: &Packet) {
        let Some(address) = self.address else { return };
        let packed = self.sequence.pack(secret, Way::Udp, packet.form, &packet.body);
        // What is lost here is soon outdated anyway.
        let _ = socket.send_to(&packed, address);
    }

    /// Who they are for the others, once that is known.
    fn introduction(&self) -> Vec<Packet> {
        let (Some(name), Some(account)) = (&self.name, &self.account) else { return Vec::new() };
        let number = self.seat.player;
        let player = Player { number, name: name.clone() };
        let player = message::player(&player, account, Ipv4Addr::UNSPECIFIED, 0);
        let known = self.known.as_ref();
        let tag = known.map(|known| (Form::ClubTag, &known.club_tag));
        let zone = known.map(|known| &known.zone).or(self.zone.as_ref()).map(|zone| (Form::Zone, zone));
        let told = tag.into_iter().chain(zone).filter(|(_, text)| !text.is_empty());
        told.map(|(form, text)| message::text_of(form, number, text)).chain([player]).collect()
    }
}

struct Hall {
    listener: TcpListener,
    socket: UdpSocket,
    secret: Secret,
    name: String,
    packs: PathBuf,
    /// Tells this server from others in a search.
    number: u32,
    begin: Instant,
    guests: Vec<Guest>,
    preparing: Option<thread::JoinHandle<Result<Track>>>,
    track: Option<Track>,
    maps_played: u32,
    /// Everybody may come in without it.
    admit: Option<Admit>,
    attendance: Arc<Mutex<Attendance>>,
}

impl Hall {
    fn new(
        listener: TcpListener,
        socket: UdpSocket,
        name: String,
        secret: Secret,
        packs: PathBuf,
    ) -> Result<Self> {
        listener.set_nonblocking(true)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            listener,
            socket,
            secret,
            name,
            packs,
            number: rand::rng().random(),
            begin: Instant::now(),
            guests: Vec::new(),
            preparing: None,
            track: None,
            maps_played: 0,
            admit: None,
            attendance: Arc::default(),
        })
    }

    fn now(&self) -> u32 {
        FIRST_MS + self.begin.elapsed().as_millis() as u32
    }

    fn run(&mut self, orders: &Receiver<Order>) -> Result<()> {
        let mut told = Instant::now();
        let mut passed: Vec<(u32, Passed)> = Vec::new();
        loop {
            match orders.try_recv() {
                Ok(Order::Play(map)) => self.prepare(map),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
            self.open_track()?;
            self.let_in();
            self.hear_lines();
            self.hear_datagrams();
            self.say_goodbye();
            let now = self.now();
            passed.retain(|(until, _)| *until > now);
            passed.extend(self.drive(now).into_iter().map(|passed| (now + TELL_PASSED_MS, passed)));
            if told.elapsed() >= TELL_CARS_EVERY {
                told = Instant::now();
                let passed: Vec<_> = passed.iter().map(|(_, passed)| *passed).collect();
                self.tell_race(&passed);
            }
            thread::sleep(PAUSE);
        }
    }

    fn prepare(&mut self, map: Vec<u8>) {
        self.maps_played += 1;
        let (number, packs) = (self.maps_played, self.packs.clone());
        self.preparing = Some(thread::spawn(move || build(number, map, &packs)));
    }

    /// Begin with a track that was prepared.
    fn open_track(&mut self) -> Result<()> {
        let Some(preparing) = self.preparing.take_if(|preparing| preparing.is_finished()) else {
            return Ok(());
        };
        let Ok(track) = preparing.join() else { bail!("the track can't be built") };
        self.track = Some(track.context("building the track")?);
        for guest in &mut self.guests {
            (guest.racer, guest.best_ms) = (None, None);
        }
        for place in 0..self.guests.len() {
            self.tell_game(place);
        }
        Ok(())
    }

    fn let_in(&mut self) {
        while let Ok((stream, from)) = self.listener.accept() {
            // Everybody else on the internet stays out, unless they need a ticket anyway.
            let is_welcome = self.admit.is_some() || is_local(from.ip());
            if !is_welcome || self.guests.len() >= 2 * MOST_PLAYERS {
                continue;
            }
            let is_free = |number: &u8| self.guests.iter().all(|guest| guest.seat.player != *number);
            let Some(player) = (1..message::SERVER).find(is_free) else { continue };
            let Ok(line) = Line::new(stream, LONGEST_MESSAGE) else { continue };
            self.guests.push(Guest {
                line,
                sequence: Sequence::default(),
                came: Instant::now(),
                seat: Seat { connection: rand::rng().random(), player },
                account: None,
                known: None,
                address: None,
                name: None,
                racer: None,
                is_watching: false,
                zone: None,
                spoke: None,
                best_ms: None,
                is_gone: false,
            });
        }
    }

    fn hear_lines(&mut self) {
        for place in 0..self.guests.len() {
            let guest = &mut self.guests[place];
            let is_slow = guest.name.is_none() && guest.came.elapsed() > JOIN_PATIENCE;
            let Ok(packets) = guest.line.receive(&self.secret) else {
                guest.is_gone = true;
                continue;
            };
            guest.is_gone |= is_slow;
            for packet in packets {
                match packet.form {
                    Form::Connection => self.hear_connection(place, &packet.body),
                    Form::Admin => self.hear_admin(place, &packet.body),
                    Form::Map if message::wants_map(&packet) => self.send_map(place),
                    Form::Chat => self.pass_on_chat(place, &packet.body),
                    Form::Zone => self.hear_zone(place, &packet.body),
                    Form::Watching => self.let_watch(place, packet.body == [1]),
                    _ => {}
                }
            }
        }
    }

    /// Tell everybody what somebody said. They can't speak for others.
    fn pass_on_chat(&mut self, place: usize, body: &[u8]) {
        let guest = &mut self.guests[place];
        let is_hasty = guest.spoke.is_some_and(|last| last.elapsed() < CHAT_PAUSE);
        let text = message::read_text_of(body).and_then(|(_, text)| clean(text));
        let Some(text) = text.filter(|_| guest.name.is_some() && !is_hasty) else { return };
        guest.spoke = Some(Instant::now());
        let said = message::text_of(Form::Chat, guest.seat.player, &text);
        self.tell_everybody(&said);
    }

    fn hear_zone(&mut self, place: usize, body: &[u8]) {
        let guest = &mut self.guests[place];
        let is_open = guest.name.is_some() && guest.known.is_none() && guest.zone.is_none();
        let zone = message::read_text_of(body).map(|(_, zone)| zone);
        let Some(zone) = zone.filter(|zone| is_open && is_zone(zone)) else { return };
        guest.zone = Some(zone.to_string());
        let told = message::text_of(Form::Zone, guest.seat.player, zone);
        self.tell_everybody(&told);
    }

    fn let_watch(&mut self, place: usize, is_watching: bool) {
        let now = self.now();
        let guest = &mut self.guests[place];
        let comes_back = std::mem::replace(&mut guest.is_watching, is_watching) && !is_watching;
        if let (true, Some(racer), Some(track)) = (comes_back, &mut guest.racer, &self.track) {
            racer.place(track, now);
        }
    }

    fn tell_everybody(&mut self, packet: &Packet) {
        let known = self.guests.iter_mut().filter(|guest| guest.name.is_some());
        known.for_each(|guest| guest.send(&self.secret, packet));
    }

    fn hear_connection(&mut self, place: usize, body: &[u8]) {
        let players = self.guests.iter().filter(|guest| guest.account.is_some()).count();
        let guest = &mut self.guests[place];
        match message::connection_kind(body) {
            Some(0) => {
                let account = message::account_of_join(body).filter(|_| guest.account.is_none());
                let known = |account: &str| self.admit.as_ref().map(|admit| admit(account));
                let answer = match account.map(|account| (account, players)) {
                    None => message::refusal("only Gearbox can join this server"),
                    Some((_, MOST_PLAYERS..)) => message::refusal("the server is full"),
                    Some((account, _)) => {
                        let known = known(account);
                        if known == Some(None) {
                            guest.send(&self.secret, &message::refusal("this room is joined from the menus"));
                            return;
                        }
                        guest.known = known.flatten();
                        guest.account = Some(account.to_string());
                        message::welcome(guest.seat)
                    }
                };
                guest.send(&self.secret, &answer);
            }
            Some(6) => guest.send(&self.secret, &message::about_server(&self.name)),
            _ => {}
        }
    }

    fn hear_admin(&mut self, place: usize, body: &[u8]) {
        let map = self.track.as_ref().map(|track| track.number);
        if map.is_some_and(|map| Status::plays(body, map)) {
            return self.seat_racer(place);
        }
        let guest = &self.guests[place];
        let is_known = guest.account.is_some() && guest.name.is_none();
        let Some(player) = message::read_players(body).pop().filter(|_| is_known) else { return };
        let guest = &mut self.guests[place];
        guest.name = Some(guest.known.as_ref().map_or(player.name, |known| known.name.clone()));
        self.introduce(place);
        // Even before there is a track, this tells a client that the server is one of ours.
        self.tell_standings();
        self.tell_game(place);
    }

    /// Tell a new player of everybody, and everybody of them.
    fn introduce(&mut self, place: usize) {
        let everybody: Vec<_> = self.guests.iter().map(Guest::introduction).collect();
        for (other, guest) in self.guests.iter_mut().enumerate().filter(|(_, guest)| guest.name.is_some()) {
            let news = everybody.iter().enumerate().filter(|(who, _)| other == place || *who == place);
            news.flat_map(|(_, packets)| packets).for_each(|packet| guest.send(&self.secret, packet));
        }
    }

    fn tell_game(&mut self, place: usize) {
        let guest = &mut self.guests[place];
        let Some(track) = self.track.as_ref().filter(|_| guest.name.is_some()) else { return };
        guest.send(
            &self.secret,
            &Game { map: track.number, race: track.number, uid: track.uid.clone() }.packet(),
        );
        guest.send(&self.secret, &message::ready());
        guest.send(&self.secret, &message::phase(guest.seat.player));
        self.tell_standings();
    }

    fn send_map(&mut self, place: usize) {
        let guest = &mut self.guests[place];
        let Some(track) = self.track.as_ref().filter(|_| guest.name.is_some()) else { return };
        guest.send(&self.secret, &message::map(guest.seat.player, &track.uid, &track.file));
    }

    fn seat_racer(&mut self, place: usize) {
        let now = self.now();
        let guest = &mut self.guests[place];
        let Some(track) = self.track.as_ref().filter(|_| guest.name.is_some()) else { return };
        guest.racer.get_or_insert_with(|| Racer::new(track, now));
    }

    fn hear_datagrams(&mut self) {
        while let Some((datagram, from)) = next_datagram(&self.socket) {
            if self.admit.is_none() && !is_local(from.ip()) {
                continue;
            }
            if packet::read_plain(&datagram) == Some((Form::Search, search::QUESTION)) {
                // Whoever may come into a room knows about it already.
                if self.admit.is_none() {
                    self.answer_search(from);
                }
                continue;
            }
            // Anybody can send a datagram, so a wrong one is nothing to stop for.
            let Ok(Some(packet)) = packet::open(&self.secret, Way::Udp, &datagram) else { continue };
            self.hear_datagram(from, &packet);
        }
    }

    fn answer_search(&self, from: SocketAddr) {
        let players = self.guests.iter().filter(|guest| guest.name.is_some()).count() as u8;
        let track = self.track.as_ref().map_or("", |track| &track.title);
        let _ = self.socket.send_to(&search::answer(self.number, players, &self.name, track), from);
    }

    fn hear_datagram(&mut self, from: SocketAddr, packet: &Packet) {
        let now = self.now();
        if packet.form == Form::Connection {
            let connection = message::probed_connection(&packet.body);
            let known = self.guests.iter_mut().find(|guest| Some(guest.seat.connection) == connection);
            let Some(guest) = known.filter(|guest| guest.account.is_some()) else { return };
            guest.address = Some(from);
            return guest.throw(&self.secret, &self.socket, &message::probe(guest.seat.connection, true));
        }
        let Some(guest) = self.guests.iter_mut().find(|guest| guest.address == Some(from)) else { return };
        if packet.form == Form::TimeSync {
            let Some(answer) = message::tell_time(&packet.body, now) else { return };
            return guest.throw(&self.secret, &self.socket, &answer);
        }
        let (Some(racer), Some(bits)) = (&mut guest.racer, message::read_inputs(packet)) else { return };
        if let Ok((first, ticks)) = inputs::read(bits) {
            racer.press(first, &ticks, now);
        }
    }

    fn say_goodbye(&mut self) {
        let before = self.guests.len();
        self.guests.retain(|guest| !guest.is_gone);
        if self.guests.len() != before {
            self.tell_standings();
        }
    }

    /// Move every car. Returns who passed what.
    fn drive(&mut self, now: u32) -> Vec<Passed> {
        let Some(track) = &self.track else { return Vec::new() };
        let mut all = Vec::new();
        let mut is_record = false;
        for guest in self.guests.iter_mut().filter(|guest| !guest.is_watching) {
            let Some(racer) = &mut guest.racer else { continue };
            let player = guest.seat.player;
            all.extend(racer.advance(track, now).into_iter().map(|time_ms| Passed { player, time_ms }));
            let Some(finish) = racer.finished else { continue };
            if guest.best_ms.is_none_or(|best| finish < best) {
                guest.best_ms = Some(finish);
                is_record = true;
            }
        }
        if is_record {
            self.tell_standings();
        }
        all
    }

    fn tell_standings(&mut self) {
        self.note_attendance();
        let known = self.guests.iter().filter(|guest| guest.name.is_some());
        let standings: Vec<_> =
            known.map(|guest| Standing { player: guest.seat.player, best_ms: guest.best_ms }).collect();
        self.tell_everybody(&message::standings(&standings));
    }

    fn note_attendance(&self) {
        let visitor = |guest: &Guest| {
            let account = guest.account.clone().filter(|_| guest.name.is_some())?;
            Some(Visitor { account, best_ms: guest.best_ms })
        };
        *self.attendance.lock().unwrap_or_else(PoisonError::into_inner) = Attendance {
            map: self.track.as_ref().map_or(0, |track| track.number),
            visitors: self.guests.iter().filter_map(visitor).collect(),
        };
    }

    fn tell_race(&mut self, passed: &[Passed]) {
        let Some(track) = &self.track else { return };
        let see = |guest: &Guest| {
            let racer = guest.racer.as_ref().filter(|_| !guest.is_watching)?;
            let car = Car::of(&racer.session, racer.placed);
            Some(Sighting { driver: guest.seat.player, time: racer.next(), car })
        };
        let cars: Vec<_> = self.guests.iter().filter_map(see).collect();
        let cars = message::cars(track.number, &write_cars(&cars));
        for guest in &mut self.guests {
            let Some(start) = guest.racer.as_ref().map(|racer| racer.start) else { continue };
            // The start comes first, for the car alone doesn't tell it.
            let state = race_clock::write(start, passed);
            let state = message::tell_race_state(guest.seat.player, track.number, &state);
            guest.throw(&self.secret, &self.socket, &state);
            guest.throw(&self.secret, &self.socket, &cars);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Client, Event, random_account};

    /// A server without a track, on any free port.
    fn open_server() -> Server {
        open_server_for(None)
    }

    fn open_server_for(admit: Option<Admit>) -> Server {
        let (listener, socket) = (0..20)
            .find_map(|_| {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
                let socket = UdpSocket::bind(listener.local_addr().ok()?).ok()?;
                Some((listener, socket))
            })
            .unwrap();
        let hall = Hall::new(listener, socket, "At home".into(), Secret::for_tests(), PathBuf::new());
        Server::open(Hall { admit, ..hall.unwrap() }).unwrap()
    }

    fn join(server: &Server, name: &str) -> Client {
        Client::join_with(format!("127.0.0.1:{}", server.port), name.into(), Duration::ZERO, || {
            Ok(Secret::for_tests())
        })
    }

    /// Wait until a client heard of these players, and return the last standings.
    fn hears_of(client: &Client, names: &[&str]) -> Vec<Standing> {
        let begin = Instant::now();
        let (mut known, mut standings) = (Vec::new(), Vec::new());
        while begin.elapsed() < Duration::from_secs(5) {
            for event in client.events() {
                match event {
                    Event::Player(player) => known.push(player.name),
                    Event::Standings(news) => standings = news,
                    Event::Closed(reason) => panic!("{reason}"),
                    _ => {}
                }
            }
            if names.iter().all(|name| known.iter().any(|known| known == name)) {
                return standings;
            }
            thread::sleep(PAUSE);
        }
        panic!("only heard of {known:?}");
    }

    #[test]
    fn players_hear_of_each_other() {
        let server = open_server();
        let first = join(&server, "First");
        hears_of(&first, &["First"]);
        let second = join(&server, "Second");
        hears_of(&second, &["First", "Second"]);
        hears_of(&first, &["Second"]);
    }

    #[test]
    fn a_room_only_admits_whom_it_knows() {
        let ticket = random_account();
        let known = ticket.clone();
        let server = open_server_for(Some(Box::new(move |account| {
            (account == known).then(|| Known {
                name: "Ann".into(),
                club_tag: "TAG".into(),
                zone: "World|Europe".into(),
            })
        })));
        let enter = |account: String| {
            let address = format!("127.0.0.1:{}", server.port);
            Client::enter(
                address,
                "Ben".into(),
                account,
                Duration::ZERO,
                crate::client::local_address,
                || Ok(Secret::for_tests()),
            )
        };
        let ann = enter(ticket.clone());
        let begin = Instant::now();
        let mut heard = Vec::new();
        while heard.len() < 4 && begin.elapsed() < Duration::from_secs(5) {
            heard.extend(ann.events().into_iter().filter_map(|event| match event {
                Event::Player(player) => Some(player.name),
                Event::ClubTag { tag, .. } => Some(tag),
                Event::Zone { zone, .. } => Some(zone),
                _ => None,
            }));
            thread::sleep(PAUSE);
        }
        // The first is what the client calls itself.
        assert_eq!(heard, ["Ben", "TAG", "World|Europe", "Ann"]);
        assert_eq!(server.attendance().visitors, [Visitor { account: ticket, best_ms: None }]);
        let stranger = enter(random_account());
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(5) {
            if stranger.events().iter().any(|event| matches!(event, Event::Closed(_))) {
                return;
            }
            thread::sleep(PAUSE);
        }
        panic!("a stranger came in");
    }

    #[test]
    fn everybody_hears_what_is_said_and_who_is_from_where() {
        let server = open_server();
        let first = join(&server, "First");
        hears_of(&first, &["First"]);
        let second = join(&server, "Second");
        hears_of(&second, &["First", "Second"]);
        // The first standings tell them that they may speak.
        hears_of(&first, &["Second"]);
        thread::sleep(100 * PAUSE);
        first.tell_zone("Mars".into());
        first.tell_zone("World|Europe|France".into());
        first.say(" \n ".into());
        first.say(format!("Hello\n{}", "!".repeat(LONGEST_CHAT)));
        first.say("too soon".into());
        let begin = Instant::now();
        let mut heard = Vec::new();
        while heard.len() < 2 && begin.elapsed() < Duration::from_secs(5) {
            heard.extend(second.events().into_iter().filter_map(|event| match event {
                Event::Zone { zone, .. } => Some(zone),
                Event::Chat { text, .. } => Some(text),
                _ => None,
            }));
            thread::sleep(PAUSE);
        }
        let said = format!("Hello{}", "!".repeat(LONGEST_CHAT - 5));
        assert_eq!(heard, ["World|Europe|France".to_string(), said]);
    }

    #[test]
    fn everybody_hears_when_the_server_ends() {
        let server = open_server();
        let client = join(&server, "First");
        hears_of(&client, &["First"]);
        drop(server);
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(5) {
            if client.events().iter().any(|event| matches!(event, Event::Closed(_))) {
                return;
            }
            thread::sleep(PAUSE);
        }
        panic!("the client still waits");
    }

    #[test]
    fn noise_does_not_stop_a_server() {
        use std::io::Write;
        let server = open_server();
        let address = (Ipv4Addr::LOCALHOST, server.port);
        std::net::TcpStream::connect(address).unwrap().write_all(&[0xff; 300]).unwrap();
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        for size in [0, 1, 2, 7, 900] {
            socket.send_to(&vec![0x80; size], address).unwrap();
        }
        hears_of(&join(&server, "First"), &["First"]);
        assert_eq!(server.error(), None);
    }
}
