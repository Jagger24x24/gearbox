//! Driving on somebody's server.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rand::RngExt;

use crate::car::{self, Sighting};
use crate::clock::Clock;
use crate::inputs::{self, Tick};
use crate::link::Link;
use crate::message::{self, Game, Player, Progress, Seat, Standing, Status};
use crate::packet::{Form, Packet};
use crate::race_clock::{self, Passed, RaceClock};
use crate::secret::Secret;

/// Where the game's servers listen, unless their owner chose another port.
pub const PORT: u16 = 2350;
const KNOCK_AGAIN: Duration = Duration::from_millis(500);
const ASK_TIME_AGAIN: Duration = Duration::from_millis(500);
/// How long a server may take to let somebody in.
const JOIN_PATIENCE: Duration = Duration::from_secs(10);
/// How long the game's own server may take to start.
const START_PATIENCE: Duration = Duration::from_secs(60);
const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub enum Event {
    /// The number that the server knows us by.
    Joined(u8),
    /// A track to load. [`Client::loaded`] tells when that is done.
    Map(Vec<u8>),
    Player(Player),
    /// Which club tag a player wears, told before who they are.
    ClubTag {
        player: u8,
        tag: String,
    },
    /// In which zone a player is at home.
    Zone {
        player: u8,
        zone: String,
    },
    /// A player says something to everybody.
    Chat {
        player: u8,
        text: String,
    },
    /// Our race starts at this time of the server's clock.
    Start(u32),
    Cars(Vec<Sighting>),
    /// Told many times over.
    Passed(Passed),
    Standings(Vec<Standing>),
    /// We are no longer on the server.
    Closed(String),
}

enum Command {
    Loaded,
    Drive {
        first: u32,
        ticks: Vec<Tick>,
    },
    /// Something that only our own servers understand.
    Tell(Form, String),
    Watch(bool),
}

/// A place on a server, until it is dropped.
pub struct Client {
    commands: Sender<Command>,
    events: Receiver<Event>,
    clock: Arc<Mutex<Clock>>,
}

impl Client {
    /// Join in the background. What becomes of it is in [`Client::events`].
    pub fn join(address: String, name: String, packs: PathBuf) -> Self {
        Self::join_with(address, name, Duration::ZERO, move || Secret::of_game(&packs))
    }

    /// Join a server that was only just started.
    pub fn join_soon(address: String, name: String, packs: PathBuf) -> Self {
        Self::join_with(address, name, START_PATIENCE, move || Secret::of_game(&packs))
    }

    /// Join a room that knows the player by this account.
    pub fn join_room(address: String, name: String, account: String, packs: PathBuf) -> Self {
        Self::enter(address, name, account, Duration::ZERO, any_address, move || Secret::of_game(&packs))
    }

    pub(crate) fn join_with(
        address: String,
        name: String,
        patience: Duration,
        secret: impl FnOnce() -> Result<Secret> + Send + 'static,
    ) -> Self {
        Self::enter(address, name, random_account(), patience, local_address, secret)
    }

    pub(crate) fn enter(
        address: String,
        name: String,
        account: String,
        patience: Duration,
        find: fn(&str) -> Result<SocketAddr>,
        secret: impl FnOnce() -> Result<Secret> + Send + 'static,
    ) -> Self {
        let (commands, orders) = channel();
        let (news, events) = channel();
        let clock = Arc::new(Mutex::new(Clock::new()));
        let kept = clock.clone();
        thread::spawn(move || {
            let visit = || -> Result<()> {
                let server = find(&address)?;
                let link = connect(server, &secret()?, patience)?;
                Visit::new(link, name, account, news.clone(), kept).run(&orders)
            };
            if let Err(error) = visit() {
                // The player may be gone already.
                let _ = news.send(Event::Closed(format!("{error:#}")));
            }
        });
        Self { commands, events, clock }
    }

    /// What happened since the last time.
    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// The server's time in ms.
    pub fn now(&self) -> Option<f64> {
        self.clock.lock().unwrap_or_else(PoisonError::into_inner).server()
    }

    /// The track is ready to be driven on.
    pub fn loaded(&self) {
        let _ = self.commands.send(Command::Loaded);
    }

    /// Tell what was pressed from a time of the server's clock on. Ticks may be told again, in case
    /// they were lost.
    pub fn drive(&self, first: u32, ticks: Vec<Tick>) {
        let _ = self.commands.send(Command::Drive { first, ticks });
    }

    /// Say something to everybody. The game's own servers don't hear it.
    pub fn say(&self, text: String) {
        let _ = self.commands.send(Command::Tell(Form::Chat, text));
    }

    /// Tell where we are at home, once the server has told of its standings.
    pub fn tell_zone(&self, zone: String) {
        let _ = self.commands.send(Command::Tell(Form::Zone, zone));
    }

    /// Take the car off the track to watch the others, or drive again.
    pub fn watch(&self, is_watching: bool) {
        let _ = self.commands.send(Command::Watch(is_watching));
    }
}

/// Connect as soon as the server lets anybody in.
fn connect(server: SocketAddr, secret: &Secret, patience: Duration) -> Result<Link> {
    let start = Instant::now();
    loop {
        match Link::connect(server, secret.clone()) {
            Err(_) if start.elapsed() < patience => thread::sleep(KNOCK_AGAIN),
            link => return link,
        }
    }
}

/// Find the address of a room, which can be anywhere: the player's own server told of it.
fn any_address(address: &str) -> Result<SocketAddr> {
    let mut found = address.to_socket_addrs().with_context(|| format!("nothing is called {address}"))?;
    found.find(SocketAddr::is_ipv4).with_context(|| format!("{address} has no address of the older kind"))
}

/// Find a server's address, which has to be on this network. Online servers are the game's own matter.
pub fn local_address(address: &str) -> Result<SocketAddr> {
    let address = address.trim();
    ensure!(!address.is_empty(), "no address was given");
    let found = address.to_socket_addrs().or_else(|_| (address, PORT).to_socket_addrs());
    let found: Vec<_> = found.with_context(|| format!("nothing is called {address}"))?.collect();
    let local = found.iter().find(|found| is_local(found.ip()) && found.is_ipv4());
    local.copied().with_context(|| format!("{address} is not on this network"))
}

pub(crate) fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => address.is_loopback() || address.is_private() || address.is_link_local(),
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

/// An account for one visit, which nobody guesses. The server only needs to tell its players apart.
pub fn random_account() -> String {
    let mut random = rand::rng();
    // Sixteen bytes leave four bits of the last letter unused.
    (0..message::ACCOUNT)
        .map(|place| if place + 1 == message::ACCOUNT { 0 } else { random.random_range(0..LETTERS.len()) })
        .map(|letter| char::from(LETTERS[letter]))
        .collect()
}

struct Visit {
    link: Link,
    name: String,
    account: String,
    news: Sender<Event>,
    clock: Arc<Mutex<Clock>>,
    seat: Option<Seat>,
    is_connected: bool,
    /// Whether the server is one of ours, which tell standings.
    is_ours: bool,
    knocked: Option<Instant>,
    asked: Option<Instant>,
    game: Option<Game>,
    /// The server answers questions about maps, which it tells once.
    is_ready: bool,
    phase: u32,
    progress: Progress,
    race: RaceClock,
    /// What the server last told about the race.
    state: Vec<u8>,
}

impl Visit {
    fn new(link: Link, name: String, account: String, news: Sender<Event>, clock: Arc<Mutex<Clock>>) -> Self {
        Self {
            link,
            name,
            account,
            news,
            clock,
            seat: None,
            is_connected: false,
            is_ours: false,
            knocked: None,
            asked: None,
            game: None,
            is_ready: false,
            phase: 0,
            progress: Progress::Loading,
            race: RaceClock::default(),
            state: Vec::new(),
        }
    }

    /// Stay until the player leaves, which is no error, or until something goes wrong.
    fn run(&mut self, orders: &Receiver<Command>) -> Result<()> {
        let start = Instant::now();
        self.link.send(&message::join(&self.account))?;
        loop {
            for packet in self.link.receive()? {
                self.hear(&packet)?;
            }
            ensure!(self.is_connected || start.elapsed() < JOIN_PATIENCE, "the server doesn't answer");
            self.knock();
            self.ask_time();
            loop {
                match orders.try_recv() {
                    Ok(command) => self.obey(command)?,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
        }
    }

    fn tell(&self, event: Event) {
        // Without anybody to hear it, the next look at the orders ends the visit.
        let _ = self.news.send(event);
    }

    /// Send the first datagram until one comes back.
    fn knock(&mut self) {
        let Some(seat) = self.seat.filter(|_| !self.is_connected) else { return };
        if self.knocked.is_none_or(|last| last.elapsed() >= KNOCK_AGAIN) {
            self.knocked = Some(Instant::now());
            self.link.throw(&message::probe(seat.connection, false));
        }
    }

    fn ask_time(&mut self) {
        // The game's server drops who asks before it has told about its map.
        if self.game.is_none() || self.asked.is_some_and(|last| last.elapsed() < ASK_TIME_AGAIN) {
            return;
        }
        self.asked = Some(Instant::now());
        let now = self.clock.lock().unwrap_or_else(PoisonError::into_inner).own();
        self.link.throw(&message::ask_time(now as u32));
    }

    fn obey(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Loaded => {
                self.advance(Progress::Loaded)?;
                self.advance(Progress::Playing)
            }
            Command::Drive { first, ticks } => {
                let (Some(seat), Some(game)) = (self.seat, &self.game) else { return Ok(()) };
                let last = &ticks[ticks.len().saturating_sub(inputs::MOST_TICKS)..];
                let first = inputs::tick_time(first, ticks.len() - last.len());
                self.link.throw(&message::inputs(seat.player, game.race, &inputs::write(first, last)));
                Ok(())
            }
            Command::Tell(form, text) => {
                let Some(seat) = self.seat else { return Ok(()) };
                self.send_to_ours(&message::text_of(form, seat.player, &text))
            }
            Command::Watch(is_watching) => self.send_to_ours(&message::watching(is_watching)),
        }
    }

    /// The game's own servers could take what they don't know for an attack.
    fn send_to_ours(&mut self, packet: &Packet) -> Result<()> {
        if self.is_ours { self.link.send(packet) } else { Ok(()) }
    }

    fn advance(&mut self, progress: Progress) -> Result<()> {
        self.progress = progress;
        self.tell_status()
    }

    fn tell_status(&mut self) -> Result<()> {
        let (Some(seat), Some(game)) = (self.seat, &self.game) else { return Ok(()) };
        let (player, progress) = (seat.player, self.progress);
        self.link
            .send(&Status { player, progress, phase: self.phase, map: game.map, race: game.race }.packet())
    }

    fn hear(&mut self, packet: &Packet) -> Result<()> {
        match packet.form {
            Form::Connection => self.hear_connection(&packet.body)?,
            Form::Admin => self.hear_admin(&packet.body)?,
            Form::TimeSync => {
                if let Some((asked, server)) = message::read_time(&packet.body) {
                    self.clock.lock().unwrap_or_else(PoisonError::into_inner).learn(asked, server);
                }
            }
            Form::Mode => {
                if let Some(phase) = message::read_phase(packet) {
                    self.phase = phase;
                    self.tell_status()?;
                }
            }
            Form::Map => {
                if let Some(file) = message::read_map(packet) {
                    self.tell(Event::Map(file.to_vec()));
                }
            }
            Form::Race => {
                if let Some(state) = message::race_state(packet) {
                    self.state = state.to_vec();
                    race_clock::passed(&self.state)
                        .into_iter()
                        .for_each(|passed| self.tell(Event::Passed(passed)));
                }
            }
            Form::Cars => self.see_cars(packet)?,
            Form::Standings => {
                self.is_ours = true;
                self.tell(Event::Standings(message::read_standings(&packet.body)));
            }
            form @ (Form::ClubTag | Form::Zone | Form::Chat) => {
                let Some((player, text)) = message::read_text_of(&packet.body) else { return Ok(()) };
                let text = text.to_string();
                self.tell(match form {
                    Form::ClubTag => Event::ClubTag { player, tag: text },
                    Form::Zone => Event::Zone { player, zone: text },
                    _ => Event::Chat { player, text },
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn hear_connection(&mut self, body: &[u8]) -> Result<()> {
        match message::connection_kind(body) {
            Some(1) => {
                let seat = message::read_welcome(body)?;
                self.seat = Some(seat);
                self.tell(Event::Joined(seat.player));
            }
            Some(3) if !self.is_connected => {
                let seat = self.seat.context("the server answers out of order")?;
                self.is_connected = true;
                self.link.send(&message::connected())?;
                let address = self.link.address()?;
                let IpAddr::V4(own) = address.ip() else { bail!("the server has no IPv4 address") };
                let player = Player { number: seat.player, name: self.name.clone() };
                self.tell(Event::Player(player.clone()));
                self.link.send(&message::player(&player, &self.account, own, address.port()))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn hear_admin(&mut self, body: &[u8]) -> Result<()> {
        match body.first() {
            Some(&message::ADMIN_GAME) => {
                let Some(game) = Game::read(body) else { return Ok(()) };
                let last = self.game.replace(game.clone());
                if last.as_ref().is_none_or(|last| last.map != game.map) {
                    self.race = RaceClock::default();
                    self.advance(Progress::Loading)?;
                    self.ask_for_map()?;
                } else if last.is_some_and(|last| last.race != game.race) {
                    self.tell_status()?;
                }
            }
            Some(&message::ADMIN_READY) if !self.is_ready => {
                self.is_ready = true;
                self.ask_for_map()?;
            }
            Some(&message::ADMIN_PLAYER) => {
                message::read_players(body).into_iter().for_each(|player| self.tell(Event::Player(player)));
            }
            _ => {}
        }
        Ok(())
    }

    fn ask_for_map(&mut self) -> Result<()> {
        let (Some(seat), Some(game), true) = (self.seat, &self.game, self.is_ready) else { return Ok(()) };
        self.link.send(&message::ask_for_map(seat.player, &game.uid))
    }

    fn see_cars(&mut self, packet: &Packet) -> Result<()> {
        let Some(bits) = message::read_cars(packet) else { return Ok(()) };
        let cars = car::read_cars(bits)?;
        let own = self.seat.and_then(|seat| cars.iter().find(|car| car.driver == seat.player));
        if let Some(own) = own.filter(|_| self.progress == Progress::Playing)
            && let Some(start) = self.race.see(own.time, &own.car, &self.state)
        {
            self.tell(Event::Start(start));
        }
        self.tell(Event::Cars(cars));
        Ok(())
    }
}

/// Ask a server for its name.
pub fn ask_name(server: SocketAddr, packs: &std::path::Path) -> Result<String> {
    let mut link = Link::connect(server, Secret::of_game(packs)?)?;
    for question in message::ask_about_server() {
        link.send(&question)?;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(1) {
        let answers = link.receive()?;
        if let Some(name) = answers.iter().find_map(|answer| message::server_name(&answer.body)) {
            return Ok(name.to_string());
        }
    }
    bail!("the server doesn't answer")
}

/// This computer.
pub const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_servers_on_this_network_are_joined() {
        assert_eq!(local_address("127.0.0.1").unwrap(), SocketAddr::from(([127, 0, 0, 1], PORT)));
        assert_eq!(local_address(" 192.168.1.5:2450 ").unwrap(), SocketAddr::from(([192, 168, 1, 5], 2450)));
        for refused in ["8.8.8.8", "8.8.8.8:2350", ""] {
            assert!(local_address(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn accounts_differ_and_have_the_right_length() {
        let accounts = [random_account(), random_account()];
        assert_ne!(accounts[0], accounts[1]);
        assert!(accounts.iter().all(|account| account.len() == message::ACCOUNT && account.ends_with('A')));
    }
}
