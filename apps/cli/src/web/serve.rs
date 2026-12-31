//! The server of the player in browsers: the page, the assets, and the user's own maps, replays and skins.
//!
//! It only answers this computer, and only pages that it sent itself.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, ensure};
use gearbox_packs::install::{self, Game};
use gearbox_packs::store::{LISTING, Store};
use gearbox_platform::sites;
use serde::Serialize;

use super::relay::Relay;

/// Where the player finds the files of the user, laid out as on a computer with the game.
const DOCUMENTS: &str = "/drive_c/users/player/Documents/Trackmania";
const DOWNLOADED_BY_GAME: &str = "/drive_c/ProgramData/Trackmania";
const SIGNS: &str = "/kept/data/gearbox/signs";
const DOWNLOADS: &str = "/Downloads";
const PACKS: &str = "/drive_c/Trackmania/Packs";
const OPENPLANET: &str = "/drive_c/Trackmania/Openplanet";
const OPENPLANET_USER: &str = "/drive_c/users/player/OpenplanetNext";

const SHARED_FOLDERS: [&str; 3] = ["Maps", "Replays", "Skins"];
/// What the player needs of Openplanet's own files.
const OPENPLANET_FOLDERS: [&str; 3] = ["Fonts", "Plugins", "Scripts"];
/// Openplanet's descriptions of its functions and of the game's classes.
const OPENPLANET_FILES: [&str; 2] = ["OpenplanetCore.json", "OpenplanetNext.json"];
/// Deeper folders are left out.
const DEEPEST: u32 = 8;
const DOWNLOADS_DEPTH: u32 = 3;
const LONGEST_LINE: u64 = 8 << 10;
const MOST_HEADERS: usize = 100;

/// Assets have names that change with what they hold.
const FOREVER: &str = "public, max-age=31536000, immutable";
const ASK_AGAIN: &str = "no-cache";

#[derive(Serialize)]
struct ListedFile {
    path: String,
    address: String,
    size: u64,
    modified: u64,
}

/// The files that the player may read, by the numbers in their addresses.
#[derive(Default)]
struct Shared {
    files: Vec<PathBuf>,
    numbers: HashMap<PathBuf, usize>,
}

impl Shared {
    fn number(&mut self, file: &Path) -> usize {
        *self.numbers.entry(file.into()).or_insert_with(|| {
            self.files.push(file.into());
            self.files.len() - 1
        })
    }
}

struct Server {
    page: PathBuf,
    assets: PathBuf,
    /// The user's folders, and where the player sees them.
    folders: Vec<(PathBuf, String)>,
    /// Single files, and where the player sees them.
    files: Vec<(PathBuf, String)>,
    /// Only maps are shared from here.
    downloads: Option<PathBuf>,
    shared: Mutex<Shared>,
    relay: Relay,
}

struct Answer {
    status: Cow<'static, str>,
    kind: &'static str,
    packed: bool,
    kept: &'static str,
    body: Vec<u8>,
}

impl Answer {
    fn new(kind: &'static str, body: Vec<u8>) -> Self {
        Self { status: "200 OK".into(), kind, packed: false, kept: ASK_AGAIN, body }
    }

    fn refusal(status: &'static str) -> Self {
        Self { status: status.into(), ..Self::new("text/plain", status.into()) }
    }
}

pub fn serve(game: &Game, page: PathBuf, assets: PathBuf, port: u16) -> Result<()> {
    ensure!(Store::is_in(&assets), "no assets in {0}: run `gearbox web pack {0}`", assets.display());
    ensure!(page.join("index.html").is_file(), "no page in {}: run apps/player/web/build.sh", page.display());
    let server = Server {
        page,
        assets,
        folders: folders(game),
        files: openplanet_files(game),
        downloads: gearbox_platform::dirs::download_dir(),
        shared: Mutex::default(),
        relay: Relay::open(),
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).context("opening the port")?;
    println!(
        "Open http://localhost:{} in Chrome or Edge. Ctrl+C ends the server.",
        listener.local_addr()?.port()
    );
    std::thread::scope(|scope| {
        for connection in listener.incoming().flatten() {
            let server = &server;
            // Browsers close connections whenever they like, which is no error.
            scope.spawn(move || _ = server.talk(&connection));
        }
    });
    Ok(())
}

/// Everything that a player elsewhere needs: the files and folders here, and where it sees them.
pub fn shared_files(game: &Game, assets: PathBuf) -> Vec<(PathBuf, String)> {
    let maps =
        gearbox_platform::dirs::download_dir().map_or_else(Vec::new, |folder| downloaded_maps(&folder));
    let own = folders(game).into_iter().chain(openplanet_files(game)).chain(maps);
    [(assets, PACKS.into())].into_iter().chain(own).collect()
}

fn downloaded_maps(folder: &Path) -> Vec<(PathBuf, String)> {
    let (mut shared, mut listed) = Default::default();
    add_files(folder, DOWNLOADS, DOWNLOADS_DEPTH, &is_map, &mut shared, &mut listed);
    shared.files.into_iter().zip(listed.into_iter().map(|file| file.path)).collect()
}

fn is_map(name: &str) -> bool {
    name.to_lowercase().ends_with(".map.gbx")
}

fn openplanet_files(game: &Game) -> Vec<(PathBuf, String)> {
    install::openplanet_dirs(game).map_or_else(Vec::new, |(user, _)| {
        OPENPLANET_FILES.map(|name| (user.join(name), format!("{OPENPLANET_USER}/{name}"))).into()
    })
}

fn folders(game: &Game) -> Vec<(PathBuf, String)> {
    let mut folders = Vec::new();
    for maps in install::maps_dirs(Some(game)) {
        let Some(documents) = maps.parent() else { continue };
        let shared = SHARED_FOLDERS.map(|name| (documents.join(name), format!("{DOCUMENTS}/{name}")));
        folders.extend(shared);
    }
    folders.extend(install::downloads_dir(&game.packs).map(|folder| (folder, DOWNLOADED_BY_GAME.into())));
    folders.push((install::data_dir().join("signs"), SIGNS.into()));
    if let Some((_, own_files)) = install::openplanet_dirs(game) {
        let shared = OPENPLANET_FOLDERS.map(|name| (own_files.join(name), format!("{OPENPLANET}/{name}")));
        folders.extend(shared);
    }
    folders
}

impl Server {
    fn talk(&self, connection: &TcpStream) -> Result<()> {
        connection.set_nodelay(true)?;
        let mut reader = BufReader::new(connection);
        loop {
            let Some(request) = read_line(&mut reader)? else { return Ok(()) };
            let mut host = String::new();
            for _ in 0..MOST_HEADERS {
                let line = read_line(&mut reader)?.context("the request ended early")?;
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("host")
                {
                    host = value.trim().into();
                }
            }
            send(connection, &self.answer(&request, &host))?;
        }
    }

    fn answer(&self, request: &str, host: &str) -> Answer {
        // Another site could give its own name this computer's address, and then read the answers.
        if !is_this_computer(host) {
            return Answer::refusal("403 Forbidden");
        }
        let mut words = request.split(' ');
        let (Some("GET"), Some(address)) = (words.next(), words.next()) else {
            return Answer::refusal("405 Method Not Allowed");
        };
        let address = address.split('?').next().unwrap_or_default();
        self.find(address).unwrap_or_else(|| Answer::refusal("404 Not Found"))
    }

    fn find(&self, address: &str) -> Option<Answer> {
        if address == "/files.json" {
            return Some(Answer::new("application/json", self.list()));
        }
        if let Some(number) = address.strip_prefix("/files/") {
            let shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
            let file = shared.files.get(number.parse::<usize>().ok()?)?.clone();
            drop(shared);
            return Some(Answer::new("application/octet-stream", fs::read(file).ok()?));
        }
        if let Some(url) = address.strip_prefix(sites::RELAY) {
            let (status, body) = self.relay.answer(url)?;
            let answer = Answer::new("application/octet-stream", body);
            return Some(Answer { status: format!("{status} From another site").into(), ..answer });
        }
        if let Some(name) = address.strip_prefix("/assets/") {
            let body = fs::read(self.assets.join(plain_name(name)?)).ok()?;
            let kept = if name == LISTING { ASK_AGAIN } else { FOREVER };
            return Some(Answer { packed: true, kept, ..Answer::new("application/octet-stream", body) });
        }
        let name = match address.strip_prefix('/')? {
            "" => "index.html",
            name => plain_name(name)?,
        };
        Some(Answer::new(kind(name)?, fs::read(self.page.join(name)).ok()?))
    }

    /// The files of the user as they are now.
    fn list(&self) -> Vec<u8> {
        let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        // The player looks for this file to know that there are assets.
        let mut listed = vec![ListedFile {
            path: format!("{PACKS}/{LISTING}"),
            address: format!("/assets/{LISTING}"),
            size: 0,
            modified: 0,
        }];
        for (folder, seen_as) in &self.folders {
            add_files(folder, seen_as, DEEPEST, &|_| true, &mut shared, &mut listed);
        }
        for (file, seen_as) in &self.files {
            listed.extend(listed_file(file, seen_as.clone(), &mut shared));
        }
        if let Some(downloads) = &self.downloads {
            add_files(downloads, DOWNLOADS, DOWNLOADS_DEPTH, &is_map, &mut shared, &mut listed);
        }
        serde_json::to_vec(&listed).unwrap_or_default()
    }
}

fn add_files(
    folder: &Path,
    seen_as: &str,
    depth: u32,
    is_wanted: &dyn Fn(&str) -> bool,
    shared: &mut Shared,
    listed: &mut Vec<ListedFile>,
) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, Ok(name)) = (entry.path(), entry.file_name().into_string()) else { continue };
        let Ok(about) = fs::metadata(&path) else { continue };
        let seen_as = format!("{seen_as}/{name}");
        if about.is_dir() {
            if depth > 0 {
                add_files(&path, &seen_as, depth - 1, is_wanted, shared, listed);
            }
            continue;
        }
        if is_wanted(&name) {
            listed.extend(listed_file(&path, seen_as, shared));
        }
    }
}

fn listed_file(file: &Path, seen_as: String, shared: &mut Shared) -> Option<ListedFile> {
    let about = fs::metadata(file).ok()?;
    let modified = about.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    Some(ListedFile {
        path: seen_as,
        address: format!("/files/{}", shared.number(file)),
        size: about.len(),
        modified: modified.map_or(0, |time| time.as_secs()),
    })
}

fn is_this_computer(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    name == "localhost" || name == "127.0.0.1"
}

/// A name without folders, so that nothing outside is reached.
fn plain_name(name: &str) -> Option<&str> {
    let is_plain = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_' | '.');
    (name.chars().all(is_plain) && !name.starts_with('.')).then_some(name)
}

fn kind(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "wasm" => "application/wasm",
        _ => return None,
    })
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
    let packed = if answer.packed { "Content-Encoding: zstd\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\n{packed}\
         X-Content-Type-Options: nosniff\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\n\
         Cross-Origin-Embedder-Policy: require-corp\r\n\
         Cross-Origin-Resource-Policy: same-origin\r\n\r\n",
        answer.status,
        answer.kind,
        answer.body.len(),
        answer.kept,
    );
    connection.write_all(&[head.as_bytes(), &answer.body].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer_and_plain_names_get_answers() {
        for host in ["localhost:8080", "127.0.0.1:80", "localhost"] {
            assert!(is_this_computer(host), "{host}");
        }
        for host in ["", "evil.example:8080", "localhost.evil.example", "192.168.1.2:8080"] {
            assert!(!is_this_computer(host), "{host}");
        }
        assert_eq!(plain_name("0123abcd"), Some("0123abcd"));
        for name in ["../secret", "a/b", "..", ".hidden", "a%2fb", "a\\b"] {
            assert_eq!(plain_name(name), None, "{name}");
        }
    }

    #[test]
    fn the_server_reads_only_what_it_shares() {
        let folder = std::env::temp_dir().join(format!("gearbox-serve-{}", std::process::id()));
        for part in ["page", "assets", "Maps"] {
            fs::create_dir_all(folder.join(part)).unwrap();
        }
        fs::write(folder.join("page/index.html"), "page").unwrap();
        fs::write(folder.join("Maps/A.Map.Gbx"), "map").unwrap();
        fs::write(folder.join("secret"), "secret").unwrap();
        let server = Server {
            page: folder.join("page"),
            assets: folder.join("assets"),
            folders: vec![(folder.join("Maps"), format!("{DOCUMENTS}/Maps"))],
            files: Vec::new(),
            downloads: None,
            shared: Mutex::default(),
            relay: Relay::open(),
        };
        let get = |address: &str| server.answer(&format!("GET {address} HTTP/1.1"), "localhost:1");
        assert_eq!(get("/files/0").status, "404 Not Found");
        assert_eq!(get("/?map=A").body, b"page");
        let listed = String::from_utf8(get("/files.json").body).unwrap();
        assert!(listed.contains("Documents/Trackmania/Maps/A.Map.Gbx"), "{listed}");
        assert_eq!(get("/files/0").body, b"map");
        for address in [
            "/../secret",
            "/assets/../secret",
            "/assets/..",
            "/files/1",
            "/files/-1",
            "secret",
            "/web/https%3A%2F%2Fexample.com%2F",
        ] {
            assert_eq!(get(address).status, "404 Not Found", "{address}");
        }
        assert_eq!(server.answer("POST / HTTP/1.1", "localhost").status, "405 Method Not Allowed");
        assert_eq!(server.answer("GET / HTTP/1.1", "evil.example").status, "403 Forbidden");
        fs::remove_dir_all(folder).unwrap();
    }
}
