//! Asks a private server in place of Nadeo's, if the user's settings name one. Nadeo isn't asked anything
//! then. The server gives out a key for each account, which stays on this computer.

use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use super::dirs;
use super::internet::Answer;
use super::nadeo::{receive, value_in};
use crate::sites::Nadeo;

/// Names another file than the usual one, which is `gearbox/server.env` among the user's settings.
const FILE_VARIABLE: &str = "GEARBOX_SERVER";
/// The server drives a run again before it answers, for which it may have to build the track first.
const PATIENCE: Duration = Duration::from_secs(180);
const FOUND: u16 = 200;
const UNKNOWN_PLAYER: u16 = 401;

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // The key must not travel on to another site.
        .max_redirects(0)
        .timeout_global(Some(PATIENCE))
        .timeout_connect(Some(Duration::from_secs(5)))
        .user_agent("gearbox-player")
        .build();
    config.into()
});

/// The server, or why it can't be used.
static CHOSEN: LazyLock<Option<Result<Server, String>>> = LazyLock::new(chosen);
/// The account and its key.
static PLAYER: Mutex<Option<[String; 2]>> = Mutex::new(None);

struct Server {
    address: String,
    password: String,
}

fn chosen() -> Option<Result<Server, String>> {
    let named = std::env::var_os(FILE_VARIABLE).map(PathBuf::from);
    let file = named.or_else(|| Some(dirs::config_dir()?.join("gearbox").join("server.env")))?;
    let text = fs::read_to_string(&file).ok()?;
    let address = value_in(&text, "ADDRESS").unwrap_or_default();
    let address = address.trim_end_matches('/');
    if !is_safe(address) {
        return Some(Err(format!(
            "{} needs a line ADDRESS=https://..., or http:// for a server in your own network",
            file.display()
        )));
    }
    let password = value_in(&text, "PASSWORD").unwrap_or_default();
    Some(Ok(Server { address: address.into(), password }))
}

/// Whether the key can't be read on the way: it is encrypted, or doesn't leave the user's own network.
fn is_safe(address: &str) -> bool {
    if let Some(rest) = address.strip_prefix("https://") {
        return !rest.is_empty() && !rest.contains(['/', '@', '?', '#']);
    }
    let Some(host) = address.strip_prefix("http://") else { return false };
    if let Some((inside, port)) = host.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        let is_near = |ip: Ipv6Addr| ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local();
        return inside.parse().is_ok_and(is_near) && (port.is_empty() || is_port(port.strip_prefix(':')));
    }
    let (name, port) = host.split_once(':').map_or((host, None), |(name, port)| (name, Some(port)));
    let is_near = |ip: Ipv4Addr| {
        // The second kind is how private networks over the internet, like Tailscale's, count.
        let is_shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
        ip.is_loopback() || ip.is_private() || ip.is_link_local() || is_shared
    };
    (name == "localhost" || name.parse().is_ok_and(is_near)) && (port.is_none() || is_port(port))
}

fn is_port(text: Option<&str>) -> bool {
    text.is_some_and(|text| text.parse::<u16>().is_ok())
}

fn server() -> Result<&'static Server, String> {
    CHOSEN.as_ref().ok_or("there is no server of your own")?.as_ref().map_err(Clone::clone)
}

/// Whether the user has a server of their own.
pub fn is_set() -> bool {
    CHOSEN.is_some()
}

/// Where the server is, without the port that it answers at.
pub fn host() -> Result<&'static str, String> {
    let address = &server()?.address;
    let place = address.split_once("://").map_or(&**address, |(_, place)| place);
    Ok(place.rsplit_once(':').filter(|(_, port)| is_port(Some(port))).map_or(place, |(host, _)| host))
}

/// Tell the server who plays, which gives them an account the first time. Returns the account.
pub fn join(name: &str, zone: &str) -> Result<String, String> {
    let about = json!({ "name": name, "zone": zone });
    if let Some([account, _]) = player() {
        match ask("/gearbox/player", Some(&about.to_string()))? {
            (FOUND, _) => return Ok(account),
            // It lost its players, so everybody starts again.
            (UNKNOWN_PLAYER, _) => {}
            refusal => return Err(reason(refusal)),
        }
    }
    let server = server()?;
    let about = json!({ "name": name, "zone": zone, "password": server.password });
    let answer = receive(AGENT.post(format!("{}/gearbox/join", server.address)).send(about.to_string()))?;
    if answer.0 != FOUND {
        return Err(reason(answer));
    }
    let answer: Value = serde_json::from_slice(&answer.1).map_err(|error| error.to_string())?;
    let (Some(account), Some(key)) = (answer["account"].as_str(), answer["key"].as_str()) else {
        return Err("the server answered something unknown".into());
    };
    let player = [account.to_owned(), key.to_owned()];
    keep(&server.address, &player).map_err(|error| format!("keeping the account: {error}"))?;
    *PLAYER.lock().unwrap_or_else(PoisonError::into_inner) = Some(player);
    Ok(account.into())
}

/// Ask the server something as the player, or send it a text.
pub fn ask(path: &str, sent: Option<&str>) -> Answer {
    let address = format!("{}{path}", server()?.address);
    let [_, key] = player().ok_or("the server doesn't know you yet: open the menus once")?;
    let key = format!("Bearer {key}");
    receive(match sent {
        Some(sent) => AGENT.post(address).header("Authorization", key).send(sent),
        None => AGENT.get(address).header("Authorization", key).call(),
    })
}

/// Ask what Nadeo's servers would be asked otherwise.
pub fn read(url: &str, kind: Nadeo) -> Answer {
    server()?;
    if kind == Nadeo::Account {
        let [account, _] = player().ok_or("the server doesn't know you yet")?;
        return Ok((FOUND, account.into_bytes()));
    }
    let address = url.strip_prefix("https://").unwrap_or(url);
    ask(&format!("/nadeo/{address}"), None)
}

fn reason((status, content): (u16, Vec<u8>)) -> String {
    format!("your server says: {} (status {status})", String::from_utf8_lossy(&content))
}

/// The player's account on the server, if they have one.
fn player() -> Option<[String; 2]> {
    let mut player = PLAYER.lock().unwrap_or_else(PoisonError::into_inner);
    if player.is_none() {
        let known: Value = serde_json::from_slice(&fs::read(accounts_file()?).ok()?).ok()?;
        let own = &known[&server().ok()?.address];
        *player = Some([own["account"].as_str()?.into(), own["key"].as_str()?.into()]);
    }
    player.clone()
}

fn accounts_file() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("gearbox").join("server-accounts.json"))
}

fn keep(address: &str, [account, key]: &[String; 2]) -> std::io::Result<()> {
    let file = accounts_file().ok_or(std::io::ErrorKind::NotFound)?;
    let known = fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok());
    let mut known: Value = known.filter(Value::is_object).unwrap_or_else(|| json!({}));
    known[address] = json!({ "account": account, "key": key });
    file.parent().map(fs::create_dir_all).transpose()?;
    write_secret(&file, known.to_string().as_bytes())
}

/// Write a file that only the user can read.
fn write_secret(file: &Path, content: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let unfinished = file.with_extension("part");
    std::io::Write::write_all(&mut options.open(&unfinished)?, content)?;
    fs::rename(unfinished, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_only_travel_encrypted_or_nearby() {
        for address in [
            "https://records.example.com",
            "https://example.com:8443",
            "http://localhost:8340",
            "http://127.0.0.1:8340",
            "http://192.168.1.2:8340",
            "http://100.100.1.2:8340",
            "http://10.0.0.2",
            "http://[::1]:8340",
        ] {
            assert!(is_safe(address), "{address}");
        }
        for address in [
            "",
            "https://",
            "http://records.example.com",
            "http://8.8.8.8:8340",
            "http://100.200.1.2",
            "http://192.168.1.2@example.com",
            "http://localhost.example.com",
            "http://127.0.0.1:8340/a",
            "http://[2001:db8::1]:80",
            "https://a@example.com",
            "ftp://127.0.0.1",
        ] {
            assert!(!is_safe(address), "{address}");
        }
    }
}
