//! Talks to the players over HTTP.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use super::answers::{self, Content, Query};
use super::rooms;
use super::{Server, clubs};

const LONGEST_LINE: u64 = 16 << 10;
const MOST_HEADERS: usize = 100;
/// An hour of inputs fits in.
const LARGEST_BODY: usize = 12 << 20;
const LARGEST_SMALL_BODY: usize = 4 << 10;
const MOST_CONNECTIONS: usize = 64;
/// How long somebody may say nothing.
const PATIENCE: Duration = Duration::from_secs(30);
/// Makes trying out passwords slow.
const PENALTY: Duration = Duration::from_secs(2);
const NADEO: &str = "/nadeo/";
const NADEOS_ORDERS: &str = "/nadeo/live-services.trackmania.nadeo.live/api/token/";
const ROOM: &str = "/gearbox/rooms/";
const RECORD: &str = "/gearbox/records/";

#[derive(Default)]
struct Request {
    method: String,
    address: String,
    key: String,
    length: usize,
    /// Whether the player closes the connection afterwards.
    is_last: bool,
}

struct Answer {
    status: &'static str,
    kind: &'static str,
    body: Vec<u8>,
}

impl Answer {
    fn json(body: &Value) -> Self {
        Self { status: "200 OK", kind: "application/json", body: body.to_string().into_bytes() }
    }

    fn refusal(status: &'static str, reason: &str) -> Self {
        Self { status, kind: "text/plain; charset=utf-8", body: reason.into() }
    }

    fn missing() -> Self {
        Self::refusal("404 Not Found", "this server doesn't have that")
    }
}

pub fn serve(server: &Server, address: SocketAddr) -> Result<()> {
    let listener = TcpListener::bind(address).with_context(|| format!("opening {address}"))?;
    println!("The server is at http://{}. Ctrl+C ends it.", listener.local_addr()?);
    let connections = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for connection in listener.incoming().flatten() {
            if connections.load(Ordering::Relaxed) >= MOST_CONNECTIONS {
                continue;
            }
            connections.fetch_add(1, Ordering::Relaxed);
            let connections = &connections;
            scope.spawn(move || {
                // Players leave whenever they like, which is no error.
                _ = talk(server, &connection);
                connections.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
    Ok(())
}

fn talk(server: &Server, connection: &TcpStream) -> Result<()> {
    connection.set_nodelay(true)?;
    connection.set_read_timeout(Some(PATIENCE))?;
    connection.set_write_timeout(Some(PATIENCE))?;
    let mut reader = BufReader::new(connection);
    while let Some(request) = read_request(&mut reader)? {
        let account = server.store.owner_of(&request.key);
        // Strangers don't get to fill the memory.
        let largest = if account.is_some() { LARGEST_BODY } else { LARGEST_SMALL_BODY };
        if request.length > largest {
            return Ok(send(connection, &Answer::refusal("413 Content Too Large", "that is too much"))?);
        }
        let mut body = vec![0; request.length];
        reader.read_exact(&mut body)?;
        let body = String::from_utf8(body).context("the content is no text")?;
        send(connection, &answer(server, account.as_deref(), &request, &body))?;
        if request.is_last {
            break;
        }
    }
    Ok(())
}

fn answer(server: &Server, account: Option<&str>, request: &Request, body: &str) -> Answer {
    let (path, query) = request.address.split_once('?').unwrap_or((&request.address, ""));
    if (request.method.as_str(), path) == ("POST", "/gearbox/join") {
        return join(server, body);
    }
    let Some(account) = account else {
        return Answer::refusal("401 Unauthorized", "the server doesn't know this player");
    };
    match (request.method.as_str(), path) {
        ("GET", "/gearbox/records") => {
            let time = |uid: &String| server.store.record(uid, account).map(|record| record.time);
            let times = server.tracks.uids().into_iter().map(|uid| {
                let time = json!(time(&uid));
                (uid, time)
            });
            Answer::json(&Value::Object(times.collect()))
        }
        ("POST", "/gearbox/player") => {
            let about: Value = serde_json::from_str(body).unwrap_or_default();
            match server.store.rename(account, text(&about, "name"), text(&about, "zone")) {
                Ok(()) => Answer::json(&json!({ "account": account })),
                Err(error) => Answer::refusal("409 Conflict", &format!("{error:#}")),
            }
        }
        ("POST", path) if path.starts_with(RECORD) => judge(server, account, &path[RECORD.len()..], body),
        ("POST", path) if path.starts_with(NADEOS_ORDERS) => {
            let order = &path[NADEOS_ORDERS.len()..];
            let done = rooms::link(server, order).or_else(|| clubs::toggle_tag(server, account, order));
            done.map_or_else(Answer::missing, |done| Answer::json(&done))
        }
        ("POST", path) if path.starts_with(ROOM) => {
            match server.rooms.join(server, &path[ROOM.len()..], account) {
                Ok(ticket) => Answer::json(&ticket),
                Err(error) => Answer::refusal("409 Conflict", &format!("{error:#}")),
            }
        }
        ("GET", path) if path.starts_with(NADEO) => {
            match answers::answer(server, account, &path[NADEO.len()..], &Query::parse(query)) {
                Some(Content::Json(body)) => Answer::json(&body),
                Some(Content::File(body)) => {
                    Answer { status: "200 OK", kind: "application/octet-stream", body }
                }
                None => {
                    eprintln!("not here: {}?{query}", &path[NADEO.len()..]);
                    Answer::missing()
                }
            }
        }
        _ => Answer::missing(),
    }
}

fn join(server: &Server, body: &str) -> Answer {
    let about: Value = serde_json::from_str(body).unwrap_or_default();
    if text(&about, "password") != server.password {
        std::thread::sleep(PENALTY);
        return Answer::refusal("403 Forbidden", "the server's password is another one");
    }
    let (name, zone) = (text(&about, "name"), text(&about, "zone"));
    match server.store.join(name, zone) {
        Ok([account, key]) => {
            println!("{} joined", name.trim());
            Answer::json(&json!({ "account": account, "key": key }))
        }
        Err(error) => Answer::refusal("409 Conflict", &format!("{error:#}")),
    }
}

/// Drive a run again, and keep it if it is the player's best.
fn judge(server: &Server, account: &str, uid: &str, run: &str) -> Answer {
    let Some(track) = server.track(uid) else { return Answer::missing() };
    let record = match server.referee.check(&track, run) {
        Ok(record) => record,
        Err(error) => return Answer::refusal("422 Unprocessable Content", &format!("{error:#}")),
    };
    let time = record.time;
    match server.store.add_record(uid, account, record, run) {
        Ok(is_best) => {
            if is_best {
                let name = server.store.player(account).map(|player| player.name).unwrap_or_default();
                let track = track.header.name.as_deref().unwrap_or(uid);
                println!("{name} drove {track} in {:.3} s", f64::from(time) / 1000.0);
            }
            Answer::json(&json!({ "time": time, "isBest": is_best }))
        }
        Err(error) => {
            eprintln!("keeping a record: {error:#}");
            Answer::refusal("500 Internal Server Error", "the server couldn't keep the record")
        }
    }
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

/// The next request, or nothing at the end of the connection.
fn read_request(reader: &mut impl BufRead) -> Result<Option<Request>> {
    let Some(first) = read_line(reader)? else { return Ok(None) };
    let mut words = first.split(' ').map(String::from);
    let mut request = Request {
        method: words.next().unwrap_or_default(),
        address: words.next().context("the request has no address")?,
        ..Request::default()
    };
    for _ in 0..MOST_HEADERS {
        let line = read_line(reader)?.context("the request ended early")?;
        if line.is_empty() {
            return Ok(Some(request));
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "authorization" => request.key = value.strip_prefix("Bearer ").unwrap_or_default().into(),
            "content-length" => request.length = value.parse()?,
            "connection" => request.is_last = value.eq_ignore_ascii_case("close"),
            // The length would be another one.
            "transfer-encoding" => anyhow::bail!("the content comes in parts"),
            _ => {}
        }
    }
    anyhow::bail!("the request has too many headers")
}

/// A line without its end, or nothing at the end of the connection.
fn read_line(reader: &mut impl BufRead) -> Result<Option<String>> {
    let mut line = String::new();
    if reader.by_ref().take(LONGEST_LINE).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    ensure!(line.ends_with('\n'), "a line is too long");
    Ok(Some(line.trim_end().into()))
}

fn send(mut connection: &TcpStream, answer: &Answer) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\r\n",
        answer.status,
        answer.kind,
        answer.body.len(),
    );
    connection.write_all(&[head.as_bytes(), &answer.body].concat())
}
