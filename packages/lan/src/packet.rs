//! One message on the wire. Over TCP each has its length in front, over UDP it is a datagram.

use anyhow::{Context, Result, bail, ensure};

use crate::secret::{SIGNATURE, Secret};

const FLAGS: u8 = 0x80;
const COMPRESSED: u8 = 1;
const PART: u8 = 2;
const LAST_PART: u8 = 4;
const CHECKSUM: usize = 4;
const CHECKSUM_SEED: u64 = 0xE578_BDAB_9CF4_8057;
/// The longest message to a client. No map is anywhere near as large.
pub const LONGEST: usize = 64 << 20;

/// What a message is about, by the number the game gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Form {
    /// Look for servers. Only ours answer.
    Search = 0,
    Found = 1,
    Ping = 2,
    Connection = 3,
    Admin = 6,
    TimeSync = 7,
    Mode = 12,
    Map = 13,
    Race = 15,
    NewPing = 16,
    Cars = 18,
    /// The players and their times. Only our servers send it.
    Standings = 40,
    /// The club tag of a player. Only our servers send it.
    ClubTag = 41,
    /// The zone of a player, whose flag they have. Only ours tell it.
    Zone = 42,
    /// What a player says to everybody. Only ours tell it.
    Chat = 43,
    /// Whether a player only watches the others. Only our clients send it.
    Watching = 44,
    Other = 255,
}

impl Form {
    fn from_number(number: u8) -> Self {
        use Form::*;
        let known = [
            Search, Found, Ping, Connection, Admin, TimeSync, Mode, Map, Race, NewPing, Cars, Standings,
            ClubTag, Zone, Chat, Watching,
        ];
        known.into_iter().find(|&form| form as u8 == number).unwrap_or(Other)
    }

    /// Whether its messages are numbered, by the form's number.
    fn is_numbered(number: u8) -> bool {
        matches!(number, 2 | 4..=13 | 15..=17)
    }

    fn is_checked(number: u8) -> bool {
        number > 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub form: Form,
    pub body: Vec<u8>,
}

/// Numbers the messages of one connection.
#[derive(Default)]
pub struct Sequence(u16);

impl Sequence {
    pub fn pack(&mut self, secret: &Secret, way: Way, form: Form, body: &[u8]) -> Vec<u8> {
        let mut head = vec![FLAGS, form as u8];
        if Form::is_numbered(form as u8) {
            head.extend(self.0.to_le_bytes());
            self.0 = self.0.wrapping_add(1);
        }
        let check = if Form::is_checked(form as u8) { check(secret, way, &head, body) } else { Vec::new() };
        [head, check, body.to_vec()].concat()
    }
}

fn check(secret: &Secret, way: Way, head: &[u8], body: &[u8]) -> Vec<u8> {
    match way {
        Way::Tcp => secret.sign(head, body).to_vec(),
        Way::Udp => {
            let hash = xxh64(&[head, &[0; CHECKSUM], body].concat(), CHECKSUM_SEED);
            ((hash ^ (hash >> 32)) as u32).to_le_bytes().to_vec()
        }
    }
}

/// A message that anybody may read, from before there is a connection.
pub fn plain(form: Form, body: &[u8]) -> Vec<u8> {
    [&[FLAGS, form as u8], body].concat()
}

pub fn read_plain(packet: &[u8]) -> Option<(Form, &[u8])> {
    let [FLAGS, number, body @ ..] = packet else { return None };
    (!Form::is_checked(*number)).then(|| (Form::from_number(*number), body))
}

/// Put the length in front, for TCP.
pub fn framed(packet: &[u8]) -> Vec<u8> {
    [&(packet.len() as u32).to_le_bytes(), packet].concat()
}

/// Take the first whole message off what came over TCP.
pub fn next_frame(received: &mut Vec<u8>, longest: usize) -> Result<Option<Vec<u8>>> {
    let Some(length) = received.first_chunk::<4>() else { return Ok(None) };
    let length = u32::from_le_bytes(*length) as usize;
    ensure!(length <= longest, "a message of {length} bytes");
    if received.len() < 4 + length {
        return Ok(None);
    }
    let rest = received.split_off(4 + length);
    let packet = std::mem::replace(received, rest);
    Ok(Some(packet[4..].to_vec()))
}

/// The parts of a long message that came over UDP so far.
#[derive(Default)]
pub struct Parts {
    /// The form and the number of the message.
    message: [u8; 3],
    next: u8,
    bytes: Vec<u8>,
}

impl Parts {
    /// Open a datagram, which may complete a message. One that misses a part is given up.
    pub fn open(&mut self, secret: &Secret, datagram: &[u8]) -> Result<Option<Packet>> {
        let [flags, form, low, high, place, ..] = *datagram else { return open(secret, Way::Udp, datagram) };
        if flags & PART == 0 {
            return open(secret, Way::Udp, datagram);
        }
        let (head, rest) = datagram.split_at(5);
        let (found, rest) = rest.split_at_checked(CHECKSUM).context("a part without its checksum")?;
        ensure!(found == check(secret, Way::Udp, head, rest), "a part with a wrong checksum");
        let (size, bytes) = rest.split_first_chunk().context("a part without its size")?;
        ensure!(bytes.len() == usize::from(u16::from_le_bytes(*size)), "a part of another size than it says");
        let message = [form, low, high];
        if place == 0 {
            *self = Self { message, next: 0, bytes: Vec::new() };
        }
        if self.message != message || self.next != place {
            return Ok(None);
        }
        self.bytes.extend(bytes);
        self.next = place.wrapping_add(1);
        if flags & LAST_PART == 0 {
            return Ok(None);
        }
        let bytes = std::mem::take(&mut self.bytes);
        let body = if flags & COMPRESSED == 0 { bytes } else { unpack(&bytes, &secret.dictionary)? };
        Ok(Some(Packet { form: Form::from_number(form), body }))
    }
}

/// Check and open a whole message. Over TCP none came in parts so far.
pub fn open(secret: &Secret, way: Way, packet: &[u8]) -> Result<Option<Packet>> {
    let [flags, number, ..] = *packet else { bail!("a message without a head") };
    let head = if Form::is_numbered(number) { 4 } else { 2 };
    if flags & PART != 0 {
        return Ok(None);
    }
    let size = match way {
        _ if !Form::is_checked(number) => 0,
        Way::Tcp => SIGNATURE,
        Way::Udp => CHECKSUM,
    };
    let (head, rest) = packet.split_at_checked(head).context("a message without a head")?;
    let (found, body) = rest.split_at_checked(size).context("a message without its checksum")?;
    ensure!(size == 0 || found == check(secret, way, head, body), "a message with a wrong checksum");
    let body = if flags & COMPRESSED == 0 { body.to_vec() } else { unpack(body, &secret.dictionary)? };
    Ok(Some(Packet { form: Form::from_number(number), body }))
}

/// Unpack an LZ4 block after its size.
fn unpack(packed: &[u8], dictionary: &[u8]) -> Result<Vec<u8>> {
    let (size, packed) = packed.split_first_chunk::<4>().context("a packed message without its size")?;
    let size = u32::from_le_bytes(*size) as usize;
    ensure!(size <= LONGEST, "a packed message of {size} bytes");
    let mut bytes = packed.iter().copied();
    let mut out = dictionary.to_vec();
    let end = dictionary.len() + size;
    while out.len() < end {
        let token = next(&mut bytes)?;
        let literals = length(token >> 4, &mut bytes)?;
        ensure!(out.len() + literals <= end, "a packed message is longer than it says");
        for _ in 0..literals {
            out.push(next(&mut bytes)?);
        }
        if out.len() == end {
            break;
        }
        let distance = usize::from(u16::from_le_bytes([next(&mut bytes)?, next(&mut bytes)?]));
        let copied = length(token & 15, &mut bytes)? + 4;
        ensure!(distance > 0 && distance <= out.len(), "a packed message refers to nothing");
        ensure!(out.len() + copied <= end, "a packed message is longer than it says");
        for _ in 0..copied {
            out.push(out[out.len() - distance]);
        }
    }
    Ok(out.split_off(dictionary.len()))
}

fn next(bytes: &mut impl Iterator<Item = u8>) -> Result<u8> {
    bytes.next().context("a packed message ends too early")
}

/// A length of which only the start is in the token when it is long.
fn length(start: u8, bytes: &mut impl Iterator<Item = u8>) -> Result<usize> {
    let mut length = usize::from(start);
    let mut more = start == 15;
    while more {
        let byte = next(bytes)?;
        length += usize::from(byte);
        more = byte == u8::MAX;
    }
    Ok(length)
}

const PRIMES: [u64; 5] = [
    0x9E37_79B1_85EB_CA87,
    0xC2B2_AE3D_27D4_EB4F,
    0x1656_67B1_9E37_79F9,
    0x85EB_CA77_C2B2_AE63,
    0x27D4_EB2F_1656_67C5,
];

fn mixed(sum: u64, input: u64) -> u64 {
    sum.wrapping_add(input.wrapping_mul(PRIMES[1])).rotate_left(31).wrapping_mul(PRIMES[0])
}

/// The hash XXH64.
fn xxh64(data: &[u8], seed: u64) -> u64 {
    let word = |bytes: &[u8]| u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
    let (stripes, rest) = data.as_chunks::<32>();
    let mut hash = if data.len() < 32 {
        seed.wrapping_add(PRIMES[4])
    } else {
        let mut lanes = [
            seed.wrapping_add(PRIMES[0]).wrapping_add(PRIMES[1]),
            seed.wrapping_add(PRIMES[1]),
            seed,
            seed.wrapping_sub(PRIMES[0]),
        ];
        for stripe in stripes {
            for (lane, bytes) in lanes.iter_mut().zip(stripe.as_chunks::<8>().0) {
                *lane = mixed(*lane, word(bytes));
            }
        }
        let turned = lanes.iter().zip([1, 7, 12, 18]).map(|(lane, by)| lane.rotate_left(by));
        lanes.iter().fold(turned.fold(0, u64::wrapping_add), |hash, &lane| {
            (hash ^ mixed(0, lane)).wrapping_mul(PRIMES[0]).wrapping_add(PRIMES[3])
        })
    };
    hash = hash.wrapping_add(data.len() as u64);
    let (words, mut bytes) = rest.as_chunks::<8>();
    for eight in words {
        hash = (hash ^ mixed(0, word(eight))).rotate_left(27).wrapping_mul(PRIMES[0]).wrapping_add(PRIMES[3]);
    }
    if let Some((four, last)) = bytes.split_first_chunk::<4>() {
        hash ^= u64::from(u32::from_le_bytes(*four)).wrapping_mul(PRIMES[0]);
        hash = hash.rotate_left(23).wrapping_mul(PRIMES[1]).wrapping_add(PRIMES[2]);
        bytes = last;
    }
    for &byte in bytes {
        hash = (hash ^ u64::from(byte).wrapping_mul(PRIMES[4])).rotate_left(11).wrapping_mul(PRIMES[0]);
    }
    hash = (hash ^ (hash >> 33)).wrapping_mul(PRIMES[1]);
    hash = (hash ^ (hash >> 29)).wrapping_mul(PRIMES[2]);
    hash ^ (hash >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_the_published_one() {
        assert_eq!(xxh64(b"", 0), 0xEF46_DB37_51D8_E999);
        assert_eq!(xxh64(b"abc", 0), 0x44BC_2CF5_AD77_0999);
        assert_eq!(xxh64(b"Nobody inspects the spammish repetition", 0), 0xFBCE_A83C_8A37_8BF1);
    }

    #[test]
    fn a_message_survives_both_ways_and_a_changed_one_is_refused() {
        let secret = Secret::for_tests();
        let mut sequence = Sequence::default();
        for (way, form) in [(Way::Tcp, Form::Admin), (Way::Udp, Form::Cars), (Way::Udp, Form::Search)] {
            let mut packet = sequence.pack(&secret, way, form, b"hello there");
            let opened = open(&secret, way, &packet).unwrap().unwrap();
            assert_eq!(opened, Packet { form, body: b"hello there".to_vec() });
            *packet.last_mut().unwrap() ^= 1;
            assert_eq!(open(&secret, way, &packet).is_err(), form != Form::Search);
        }
    }

    #[test]
    fn parts_are_joined_unless_one_is_missing() {
        let secret = Secret::for_tests();
        let part = |place: u8, flags: u8, bytes: &[u8]| {
            let head = [FLAGS | PART | flags, Form::Race as u8, 7, 0, place];
            let body = [&(bytes.len() as u16).to_le_bytes(), bytes].concat();
            [&head[..], &check(&secret, Way::Udp, &head, &body), &body].concat()
        };
        let all = [part(0, 0, b"one "), part(1, 0, b"two "), part(2, LAST_PART, b"three")];
        let mut parts = Parts::default();
        let mut join = |datagrams: &[&Vec<u8>]| {
            datagrams.iter().filter_map(|datagram| parts.open(&secret, datagram).unwrap()).next()
        };
        let whole = Packet { form: Form::Race, body: b"one two three".to_vec() };
        assert_eq!(join(&[&all[0], &all[2]]), None);
        assert_eq!(join(&[&all[0], &all[1], &all[2]]), Some(whole));
        assert_eq!(join(&[&all[1], &all[2]]), None);
    }

    #[test]
    fn frames_are_cut_wherever_they_arrive() {
        let bytes = [framed(b"one"), framed(b""), framed(b"three")].concat();
        let (mut received, mut frames) = (Vec::new(), Vec::new());
        for byte in bytes {
            received.push(byte);
            while let Some(frame) = next_frame(&mut received, LONGEST).unwrap() {
                frames.push(frame);
            }
        }
        assert_eq!(frames, [b"one".to_vec(), Vec::new(), b"three".to_vec()]);
    }

    #[test]
    fn packed_bytes_may_refer_to_the_dictionary_and_to_themselves() {
        // "abcd" from the dictionary, then "xy" and five more of the same.
        let packed = [6 + 5, 0, 0, 0, 0x00, 8, 0, 0x21, b'x', b'y', 2, 0, 0x00];
        assert_eq!(unpack(&packed, b"abcdefgh").unwrap(), b"abcdxyxyxyx");
        assert!(unpack(&packed[..8], b"abcdefgh").is_err());
        assert!(unpack(&[9, 0, 0, 0, 0x00, 9, 0], b"abcdefgh").is_err());
    }
}
