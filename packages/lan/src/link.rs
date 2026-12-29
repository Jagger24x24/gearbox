//! A connection between a client and a server: TCP for what must arrive, UDP for what is soon outdated.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};

use crate::packet::{self, Packet, Parts, Sequence, Way};
use crate::secret::Secret;

/// How long to wait for something before other work goes on.
const PATIENCE: Duration = Duration::from_millis(2);
const PART: usize = 1 << 16;

/// The TCP side. Nothing here waits, so that one slow reader holds up nobody else.
pub struct Line {
    stream: TcpStream,
    received: Vec<u8>,
    unsent: Vec<u8>,
    /// The longest message to accept.
    longest: usize,
}

impl Line {
    pub fn new(stream: TcpStream, longest: usize) -> Result<Self> {
        stream.set_nodelay(true)?;
        stream.set_nonblocking(true)?;
        Ok(Self { stream, received: Vec::new(), unsent: Vec::new(), longest })
    }

    pub fn send(&mut self, packet: &[u8]) -> Result<()> {
        self.unsent.extend(packet::framed(packet));
        ensure!(self.unsent.len() <= 2 * packet::LONGEST, "the other side doesn't listen");
        self.flush()
    }

    /// Send what there was no room for before.
    fn flush(&mut self) -> Result<()> {
        while !self.unsent.is_empty() {
            match self.stream.write(&self.unsent) {
                Ok(sent) => drop(self.unsent.drain(..sent)),
                Err(error) if is_nothing_yet(&error) => return Ok(()),
                Err(error) => return Err(error).context("the connection is lost"),
            }
        }
        Ok(())
    }

    /// Everything that arrived.
    pub fn receive(&mut self, secret: &Secret) -> Result<Vec<Packet>> {
        self.flush()?;
        let mut part = vec![0; PART];
        let mut packets = Vec::new();
        loop {
            match self.stream.read(&mut part) {
                Ok(0) => bail!("the connection was closed"),
                Ok(size) => self.received.extend(&part[..size]),
                Err(error) if is_nothing_yet(&error) => return Ok(packets),
                Err(error) => return Err(error).context("the connection is lost"),
            }
            while let Some(frame) = packet::next_frame(&mut self.received, self.longest)? {
                packets.extend(packet::open(secret, Way::Tcp, &frame)?);
            }
        }
    }
}

pub fn is_nothing_yet(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

/// The next datagram and who sent it, if one is there.
pub fn next_datagram(socket: &UdpSocket) -> Option<(Vec<u8>, SocketAddr)> {
    let mut part = vec![0; PART];
    loop {
        match socket.recv_from(&mut part) {
            Ok((size, from)) => {
                part.truncate(size);
                return Some((part, from));
            }
            // Nobody listens there any more, which TCP will tell too.
            Err(error) if error.kind() == ErrorKind::ConnectionRefused => {}
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            Err(_) => return None,
        }
    }
}

/// Both sides of a client's connection.
pub struct Link {
    line: Line,
    socket: UdpSocket,
    sequence: Sequence,
    parts: Parts,
    secret: Secret,
}

impl Link {
    pub fn connect(server: SocketAddr, secret: Secret) -> Result<Self> {
        let stream = TcpStream::connect_timeout(&server, Duration::from_secs(5))
            .with_context(|| format!("no server answers at {server}"))?;
        // The server expects UDP from the same port.
        let socket = UdpSocket::bind(stream.local_addr()?)?;
        socket.connect(server)?;
        socket.set_nonblocking(true)?;
        let line = Line::new(stream, packet::LONGEST)?;
        Ok(Self { line, socket, sequence: Sequence::default(), parts: Parts::default(), secret })
    }

    pub fn address(&self) -> Result<SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    pub fn send(&mut self, packet: &Packet) -> Result<()> {
        let packed = self.sequence.pack(&self.secret, Way::Tcp, packet.form, &packet.body);
        self.line.send(&packed)
    }

    /// Send over UDP, where it may get lost.
    pub fn throw(&mut self, packet: &Packet) {
        let packed = self.sequence.pack(&self.secret, Way::Udp, packet.form, &packet.body);
        // A lost connection shows on the other side.
        let _ = self.socket.send(&packed);
    }

    /// Everything that arrived on both sides, after waiting a moment for it.
    pub fn receive(&mut self) -> Result<Vec<Packet>> {
        let mut packets = self.line.receive(&self.secret)?;
        while let Some((datagram, _)) = next_datagram(&self.socket) {
            // Anybody can send us a datagram, so a wrong one is no reason to stop.
            packets.extend(self.parts.open(&self.secret, &datagram).ok().flatten());
        }
        if packets.is_empty() {
            thread::sleep(PATIENCE);
        }
        Ok(packets)
    }
}
