//! What a client and a server say to each other until somebody drives.
//!
//! Many fields are the same in every message we have seen, and what they mean isn't known. They are
//! kept as they are.

use std::net::Ipv4Addr;

use anyhow::{Context, Result, ensure};

use crate::packet::{Form, Packet};

/// The number for the server itself, and for everybody.
pub const SERVER: u8 = 0xfe;
pub const EVERYBODY: u8 = 0xff;
/// The version of the messages about a connection.
const PROTOCOL: [u8; 4] = [9, 0, 0, 0];
/// The game whose messages these are.
const PROGRAM: &str = "v2026-12-20_11_00 (3.3.0)";
const PROGRAM_DATE: &str = "2026-12-20_11_00";
const PACKS: &str = "2026-12-01-18_01 (F22A886F493E54C663685BB491607D7AD26510B3782CD9AB88C6F2873D588327)";
/// How long a player's account is, in letters.
pub const ACCOUNT: usize = 22;
/// What the game calls itself on the network, and which version of its messages it speaks.
pub const GAME: &str = "ManiaPlanet";
pub const VERSION: &str = "397";
/// What stands before an account.
const BEFORE_ACCOUNT: &[u8] = b"xx\x16\0\0\0";
/// The longest name that we believe.
const LONGEST_NAME: usize = 100;
/// How long the first message over UDP is, so that later ones of that size get through.
const PROBE: usize = 1343;
/// Letters in the identifier of a map.
const MAP_UID: usize = 27;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub number: u8,
    pub name: String,
}

fn connection(kind: u8, rest: &[&[u8]]) -> Packet {
    Packet { form: Form::Connection, body: [&PROTOCOL, &[kind][..], &rest.concat()].concat() }
}

/// The kind of a message about the connection.
pub fn connection_kind(body: &[u8]) -> Option<u8> {
    body.strip_prefix(&PROTOCOL)?.first().copied()
}

pub fn short(text: &str) -> Vec<u8> {
    [&[text.len() as u8], text.as_bytes()].concat()
}

fn long(text: &str) -> Vec<u8> {
    [&(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()
}

fn number_at(body: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?))
}

/// The text at a place, which has its length in front.
fn text_at(body: &[u8], at: usize) -> Option<&str> {
    let length = number_at(body, at)? as usize;
    std::str::from_utf8(body.get(at + 4..at.checked_add(4)?.checked_add(length)?)?).ok()
}

fn find(body: &[u8], pattern: &[u8]) -> Option<usize> {
    body.windows(pattern.len()).position(|at| at == pattern)
}

pub fn ask_about_server() -> [Packet; 2] {
    [connection(7, &[]), connection(6, &[&1u32.to_le_bytes()])]
}

pub fn about_server(name: &str) -> Packet {
    connection(5, &[&long("#SRV#"), &[0; 4], &long(name)])
}

/// The name in what a server says about itself.
pub fn server_name(body: &[u8]) -> Option<&str> {
    let mark = long("#SRV#");
    text_at(body, find(body, &mark)? + mark.len() + 4)
}

pub fn join(account: &str) -> Packet {
    let game = [&[3][..], &short(GAME), &short(VERSION), &short("gearbox")].concat();
    let version = [&[2][..], &short("235"), &short(PROGRAM), &short(PACKS)].concat();
    connection(0, &[&game, &short(account), &[0; 16], &version, &[0; 39]])
}

pub fn account_of_join(body: &[u8]) -> Option<&str> {
    let mark = short("gearbox");
    let at = find(body, &mark)? + mark.len();
    std::str::from_utf8(body.get(at + 1..at + 1 + ACCOUNT)?).ok()
}

/// A place on a server: the connection's number and the player's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seat {
    pub connection: [u8; 4],
    pub player: u8,
}

pub fn welcome(seat: Seat) -> Packet {
    let accepted = 1u32.to_le_bytes();
    let rest: [&[u8]; 6] = [&[3], &accepted, &[0; 2], &seat.connection, &[seat.player], &short(PROGRAM_DATE)];
    connection(1, &rest)
}

pub fn refusal(reason: &str) -> Packet {
    let length = (reason.len() as u16).to_le_bytes();
    connection(1, &[&[3], &0u32.to_le_bytes(), &length, reason.as_bytes()])
}

pub fn read_welcome(body: &[u8]) -> Result<Seat> {
    let accepted = number_at(body, 6).context("the server's answer is too short")? != 0;
    let length = body.get(10..12).context("the server's answer is too short")?;
    let length = usize::from(u16::from_le_bytes([length[0], length[1]]));
    let (reason, rest) =
        body[12..].split_at_checked(length).context("the server's reason is longer than its answer")?;
    ensure!(accepted, "the server says: {}", String::from_utf8_lossy(reason));
    let (connection, rest) = rest.split_first_chunk().context("the server gives no number")?;
    let player = *rest.first().context("the server gives no number")?;
    Ok(Seat { connection: *connection, player })
}

/// The first message over UDP, or the answer to it.
pub fn probe(connection_number: [u8; 4], is_answer: bool) -> Packet {
    let filling: Vec<u8> = (0..PROBE).map(|place| place as u8).collect();
    connection(if is_answer { 3 } else { 2 }, &[&connection_number, &filling])
}

pub fn probed_connection(body: &[u8]) -> Option<[u8; 4]> {
    body.get(5..9)?.try_into().ok()
}

/// UDP works too.
pub fn connected() -> Packet {
    connection(4, &[&1u32.to_le_bytes()])
}

/// How far a client is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Progress {
    Loading = 0x200,
    Loaded = 0x400,
    Playing = 0x800,
}

/// What a client tells about itself as it goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub player: u8,
    pub progress: Progress,
    pub phase: u32,
    pub map: u32,
    pub race: u32,
}

impl Status {
    const SIZE: usize = 34;
    const PROGRESS_AT: usize = 5;

    pub fn packet(self) -> Packet {
        let mut body = vec![0; Self::SIZE];
        body[..5].copy_from_slice(&[1, Self::SIZE as u8 - 3, 0, self.player, 1]);
        body[5..9].copy_from_slice(&(self.progress as u32).to_le_bytes());
        let known = if self.progress == Progress::Loading { 0 } else { self.map };
        body[9..13].copy_from_slice(&known.to_le_bytes());
        body[13..17].copy_from_slice(&self.phase.to_le_bytes());
        body[18..20].copy_from_slice(&[0xff, 5]);
        body[23] = 0x19;
        body[28..32].copy_from_slice(&self.race.to_le_bytes());
        body[32..].copy_from_slice(&[1, 0xff]);
        Packet { form: Form::Admin, body }
    }

    /// Whether a client says that it drives in this race.
    pub fn plays(body: &[u8], race: u32) -> bool {
        body.len() == Self::SIZE
            && body[0] == 1
            && number_at(body, Self::PROGRESS_AT) == Some(Progress::Playing as u32)
            && number_at(body, 28) == Some(race)
    }
}

/// Who a player is, for the server and for everybody else.
pub fn player(player: &Player, account: &str, address: Ipv4Addr, port: u16) -> Packet {
    let number = player.number;
    let [a, b, c, d] = address.octets();
    let wears =
        |model: &str| [vec![1], long(model), vec![1], long("Nadeo"), vec![3, 0x13, 0x27, 0, 0]].concat();
    let parts = [
        vec![number, 3, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff],
        long(&player.name),
        vec![0, 0, 0, 0, number, 0, 0, 0, 0, 2, 0, 0, 0],
        [BEFORE_ACCOUNT, account.as_bytes()].concat(),
        vec![d, c, b, a],
        [&port.to_le_bytes()[..], &[0; 2]].concat(),
        vec![0; 5],
        // How fast the connection is.
        [100_000_000u32; 2].map(u32::to_le_bytes).concat(),
        [1u32, 0x89, 0x19].map(u32::to_le_bytes).concat(),
        vec![0; 23],
        1f32.to_le_bytes().to_vec(),
        vec![0; 41],
        long("TMN"),
        vec![0; 62],
        vec![1],
        vec![0; 24],
        vec![0xff; 4],
        vec![0; 4],
        vec![5],
    ];
    let mut body = parts.concat();
    for model in ["CarSport", "CarSnow", "CarRally", "CarDesert", "CharacterPilot"] {
        body.extend(wears(model));
    }
    let end = [
        vec![0; 30],
        1f32.to_le_bytes().to_vec(),
        vec![0; 32],
        vec![0xff; 4],
        [0u32, 0x9670_6bde, 5, 14].map(u32::to_le_bytes).concat(),
        vec![0; 53],
        vec![0xff],
    ];
    body.extend(end.concat());
    let head = [&[1][..], &(body.len() as u16).to_le_bytes()].concat();
    Packet { form: Form::Admin, body: [head, body].concat() }
}

/// Everybody whom a message about players tells of.
pub fn read_players(body: &[u8]) -> Vec<Player> {
    let marks = body.windows(BEFORE_ACCOUNT.len()).enumerate().filter(|(_, at)| *at == BEFORE_ACCOUNT);
    marks.filter_map(|(at, _)| player_before(body, at)).collect()
}

fn player_before(body: &[u8], account: usize) -> Option<Player> {
    let number_place = account.checked_sub(9)?;
    let end = number_place.checked_sub(4)?;
    let name = (1..=LONGEST_NAME).find_map(|length| {
        let start = end.checked_sub(length + 4)?;
        text_at(body, start).filter(|name| name.len() == length)
    });
    Some(Player { number: body[number_place], name: name?.to_string() })
}

/// The kinds of messages about the game that everybody plays.
pub const ADMIN_GAME: u8 = 0;
pub const ADMIN_PLAYER: u8 = 1;
/// The server has told everything about the game.
pub const ADMIN_READY: u8 = 4;

pub fn ready() -> Packet {
    Packet { form: Form::Admin, body: vec![ADMIN_READY, 0, 0] }
}

/// What a server plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    /// Goes up with each map.
    pub map: u32,
    /// Goes up with each match. All that is said about a race has this number.
    pub race: u32,
    /// The map's identifier.
    pub uid: String,
}

impl Game {
    const MAP_AT: usize = 8;
    /// How far the number of the race is before the mark in front of the identifier.
    const RACE_BEFORE: usize = 23;

    pub fn packet(&self) -> Packet {
        let mut rest = [&[1, 0, 8, 0, 0][..], &self.map.to_le_bytes(), &self.race.to_le_bytes()].concat();
        rest.extend([0; Self::RACE_BEFORE - 4]);
        rest.extend([&[0x40][..], &long(&self.uid)].concat());
        let head = [&[ADMIN_GAME][..], &(rest.len() as u16).to_le_bytes()].concat();
        Packet { form: Form::Admin, body: [head, rest].concat() }
    }

    pub fn read(body: &[u8]) -> Option<Self> {
        let mark = [&[0x40][..], &(MAP_UID as u32).to_le_bytes()].concat();
        // Our own identifiers may be a letter shorter.
        let shorter = [&[0x40][..], &(MAP_UID as u32 - 1).to_le_bytes()].concat();
        let at = find(body, &mark).or_else(|| find(body, &shorter))?;
        let race = number_at(body, at.checked_sub(Self::RACE_BEFORE)?)?;
        Some(Self { map: number_at(body, Self::MAP_AT)?, race, uid: text_at(body, at + 1)?.to_string() })
    }
}

const MAP_WANTED: u8 = 4;
const MAP_SENT: u8 = 5;
const MODE_PHASE: u8 = 11;

/// The phase of the game in which cars may drive.
pub const PHASE: u32 = 4;

pub fn ask_for_map(from: u8, uid: &str) -> Packet {
    let rest = [&[3, 0, 0, 0, 0, 0, 0, 0x40][..], &long(uid)].concat();
    let head = [&[SERVER, from, MAP_WANTED][..], &(rest.len() as u16).to_le_bytes()].concat();
    Packet { form: Form::Map, body: [head, rest].concat() }
}

pub fn wants_map(packet: &Packet) -> bool {
    packet.form == Form::Map && packet.body.get(2) == Some(&MAP_WANTED)
}

pub fn map(to: u8, uid: &str, file: &[u8]) -> Packet {
    let rest = [&[3, 0, 0, 0, 0, 0, 0, 0x40][..], &long(uid), &(file.len() as u32).to_le_bytes(), file];
    let rest = rest.concat();
    let head = [&[to, SERVER, MAP_SENT][..], &(rest.len() as u32).to_le_bytes()].concat();
    Packet { form: Form::Map, body: [head, rest].concat() }
}

pub fn read_map(packet: &Packet) -> Option<&[u8]> {
    let body = &packet.body;
    if packet.form != Form::Map || body.get(2) != Some(&MAP_SENT) {
        return None;
    }
    let size_at = 15 + 4 + number_at(body, 15)? as usize;
    let size = number_at(body, size_at)? as usize;
    body.get(size_at + 4..(size_at + 4).checked_add(size)?)
}

pub fn phase(to: u8) -> Packet {
    Packet { form: Form::Mode, body: [&[to, SERVER, MODE_PHASE][..], &PHASE.to_le_bytes()].concat() }
}

pub fn read_phase(packet: &Packet) -> Option<u32> {
    let is_phase = packet.form == Form::Mode && packet.body.get(2) == Some(&MODE_PHASE);
    if is_phase { number_at(&packet.body, 3) } else { None }
}

const SYNC_VERSION: u32 = 2014;

/// Ask what time it is, by the client's own clock.
pub fn ask_time(client: u32) -> Packet {
    let rest = [0, 0, SYNC_VERSION];
    let body = [client, rest[0], rest[1], rest[2]].map(u32::to_le_bytes).concat();
    Packet { form: Form::TimeSync, body }
}

pub fn tell_time(question: &[u8], server: u32) -> Option<Packet> {
    let full_speed = 0x7fffu16;
    let body = [
        question.get(..4)?,
        &server.to_le_bytes(),
        &[0; 2],
        &full_speed.to_le_bytes(),
        &SYNC_VERSION.to_le_bytes(),
    ];
    Some(Packet { form: Form::TimeSync, body: body.concat() })
}

/// The client's time when it asked, and the server's when it answered.
pub fn read_time(body: &[u8]) -> Option<(u32, u32)> {
    Some((number_at(body, 0)?, number_at(body, 4)?))
}

const INPUTS: u8 = 4;
const RACE_STATE: u8 = 8;
const CARS: u8 = 1;
/// Shorter messages about the race only repeat what others pressed.
const SHORT_STATE: usize = 60;

pub fn inputs(from: u8, map: u32, bits: &[u8]) -> Packet {
    let head = [&[SERVER, from, INPUTS][..], &map.to_le_bytes(), &(bits.len() as u16).to_le_bytes()];
    Packet { form: Form::Race, body: [&head.concat()[..], bits, &[0; 4]].concat() }
}

pub fn read_inputs(packet: &Packet) -> Option<&[u8]> {
    let body = &packet.body;
    let is_inputs = packet.form == Form::Race && body.get(2) == Some(&INPUTS);
    if is_inputs { sized(body, 7) } else { None }
}

/// What the server knows about the race, in a form that we only search for times.
pub fn race_state(packet: &Packet) -> Option<&[u8]> {
    let is_state = packet.form == Form::Race && packet.body.get(2) == Some(&RACE_STATE);
    if is_state { packet.body.get(7..).filter(|state| state.len() > SHORT_STATE) } else { None }
}

/// Pad it, for shorter messages about the race are of another kind.
pub fn tell_race_state(to: u8, map: u32, state: &[u8]) -> Packet {
    let head = [&[to, SERVER, RACE_STATE][..], &map.to_le_bytes(), state].concat();
    Packet { form: Form::Race, body: [&head[..], &[0; SHORT_STATE]].concat() }
}

pub fn cars(map: u32, bits: &[u8]) -> Packet {
    let head =
        [&[EVERYBODY, SERVER, CARS][..], &map.to_le_bytes(), &(bits.len() as u16).to_le_bytes()].concat();
    Packet { form: Form::Cars, body: [&head[..], bits].concat() }
}

pub fn read_cars(packet: &Packet) -> Option<&[u8]> {
    if packet.form == Form::Cars && packet.body.get(2) == Some(&CARS) { sized(&packet.body, 7) } else { None }
}

/// The bytes at a place, which have their number in front.
fn sized(body: &[u8], at: usize) -> Option<&[u8]> {
    let size = body.get(at..at + 2)?;
    body.get(at + 2..at + 2 + usize::from(u16::from_le_bytes([size[0], size[1]])))
}

/// A player's best time, and how the race of a driver goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    pub player: u8,
    pub best_ms: Option<u32>,
}

pub fn standings(standings: &[Standing]) -> Packet {
    let write = |standing: &Standing| {
        [&[standing.player][..], &standing.best_ms.unwrap_or(u32::MAX).to_le_bytes()].concat()
    };
    Packet { form: Form::Standings, body: standings.iter().flat_map(write).collect() }
}

pub fn read_standings(body: &[u8]) -> Vec<Standing> {
    let read = |bytes: &[u8]| {
        let time = u32::from_le_bytes(bytes[1..].try_into().expect("four bytes"));
        Standing { player: bytes[0], best_ms: Some(time).filter(|&time| time != u32::MAX) }
    };
    body.as_chunks::<5>().0.iter().map(|bytes| read(bytes)).collect()
}

/// A text about a player, or from them: their club tag, their zone or what they say.
pub fn text_of(form: Form, player: u8, text: &str) -> Packet {
    Packet { form, body: [&[player], text.as_bytes()].concat() }
}

pub fn read_text_of(body: &[u8]) -> Option<(u8, &str)> {
    let (&player, text) = body.split_first()?;
    Some((player, std::str::from_utf8(text).ok()?))
}

pub fn watching(is_watching: bool) -> Packet {
    Packet { form: Form::Watching, body: vec![is_watching.into()] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_looks_like_one_of_the_game() {
        let who = Player { number: 0xed, name: "DefaultUser".into() };
        let packet = player(&who, "AQIDBAUGBwgJCgsMDQ4PEA", Ipv4Addr::new(192, 168, 1, 246), 40204);
        // The game's own message for this name has as many bytes.
        assert_eq!(packet.body.len(), 565);
        assert_eq!(packet.body[1..3], 562u16.to_le_bytes());
        let twice = [&packet.body[..], &packet.body[3..]].concat();
        assert_eq!(read_players(&twice), [who.clone(), who]);
    }

    #[test]
    fn a_seat_is_given_or_refused_with_a_reason() {
        let seat = Seat { connection: [1, 2, 3, 4], player: 186 };
        assert_eq!(read_welcome(&welcome(seat).body).unwrap(), seat);
        let mut refusal = [&PROTOCOL[..], &[1, 3, 0, 0, 0, 0, 4, 0], b"full"].concat();
        assert_eq!(read_welcome(&refusal).unwrap_err().to_string(), "the server says: full");
        refusal.truncate(14);
        assert!(read_welcome(&refusal).is_err());
    }

    #[test]
    fn what_one_side_says_the_other_understands() {
        let uid = "ypPmohQofd72MyTsIsijKfrJH98";
        let game = Game { map: 3, race: 5, uid: uid.to_string() };
        assert_eq!(Game::read(&game.packet().body), Some(game));
        assert_eq!(read_map(&map(7, uid, b"GBX...")), Some(&b"GBX..."[..]));
        assert_eq!(read_phase(&phase(7)), Some(PHASE));
        assert_eq!(read_time(&tell_time(&ask_time(5).body, 9).unwrap().body), Some((5, 9)));
        assert_eq!(read_inputs(&inputs(7, 2, b"abcd")), Some(&b"abcd"[..]));
        assert_eq!(read_cars(&cars(2, b"abcd")), Some(&b"abcd"[..]));
        assert_eq!(server_name(&about_server("At home").body), Some("At home"));
        assert_eq!(probed_connection(&probe([4, 3, 2, 1], false).body), Some([4, 3, 2, 1]));
        assert_eq!(account_of_join(&join("AQIDBAUGBwgJCgsMDQ4PEA").body), Some("AQIDBAUGBwgJCgsMDQ4PEA"));
        let status = Status { player: 7, progress: Progress::Playing, phase: PHASE, map: 1, race: 2 };
        assert!(Status::plays(&status.packet().body, 2) && !Status::plays(&status.packet().body, 3));
        let times = [Standing { player: 7, best_ms: Some(20_174) }, Standing { player: 8, best_ms: None }];
        assert_eq!(read_text_of(&text_of(Form::ClubTag, 7, "$f00TAG").body), Some((7, "$f00TAG")));
        assert_eq!(read_standings(&standings(&times).body), times);
    }
}
