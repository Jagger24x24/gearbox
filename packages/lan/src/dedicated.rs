//! The game's own dedicated server, started for a match. The game can join it, which it can't with
//! ours: it wants a server that runs a whole game mode.

use std::ffi::OsString;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, ensure};
use rand::RngExt;

use crate::remote::{self, Remote};
use crate::search::PORTS;

const PROGRAM: &str = if cfg!(windows) { "TrackmaniaServer.exe" } else { "TrackmaniaServer" };
/// What the program needs from its folder.
const PACKS: &str = "Packs";
const MODE: &str = "Trackmania/TM_TimeAttack_Online.Script.txt";

/// A running server, until it is dropped.
pub struct Dedicated {
    process: Child,
    /// Its settings, maps and logs, which go when it does.
    folder: PathBuf,
    remote_port: u16,
    password: String,
    pub port: u16,
}

/// Whether the server's program is in a folder.
pub fn is_in(folder: &Path) -> bool {
    folder.join(PROGRAM).is_file() && folder.join(PACKS).is_dir()
}

impl Dedicated {
    /// Start the program from its folder. It takes some seconds until it lets anybody in.
    pub fn start(program: &Path, name: &str, map: &[u8]) -> Result<Self> {
        ensure!(is_in(program), "Trackmania's server is not in {}", program.display());
        let port = PORTS.into_iter().find(|&port| is_free(port)).context("every port is taken")?;
        let remote_port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port();
        let secret: u128 = rand::rng().random();
        let password = format!("{secret:032x}");
        let folder = std::env::temp_dir().join(format!("gearbox-server-{:016x}", secret as u64));
        fs::create_dir(&folder).with_context(|| folder.display().to_string())?;
        let started = prepare(&folder, name, map, [port, remote_port], &password)
            .and_then(|()| run(program, &folder, name));
        match started {
            Ok(process) => Ok(Self { process, folder, remote_port, password, port }),
            Err(error) => {
                let _ = fs::remove_dir_all(&folder);
                Err(error)
            }
        }
    }

    /// Go on to another map with everybody.
    pub fn play(&self, map: &[u8]) -> Result<()> {
        let file = keep_map(&self.folder, map)?;
        let mut remote = Remote::connect(self.remote_port, &self.password)?;
        // It refuses a map that it has already.
        if remote.call("InsertMap", &[&file]).is_err() {
            remote.call("ChooseNextMap", &[&file])?;
        }
        remote.call("NextMap", &[])
    }

    /// Why the server stopped, if it did.
    pub fn error(&mut self) -> Option<String> {
        let status = self.process.try_wait().ok()??;
        Some(format!("Trackmania's server stopped ({status})"))
    }
}

impl Drop for Dedicated {
    fn drop(&mut self) {
        // It may have stopped by itself.
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn is_free(port: u16) -> bool {
    let everywhere = (Ipv4Addr::UNSPECIFIED, port);
    TcpListener::bind(everywhere).is_ok() && UdpSocket::bind(everywhere).is_ok()
}

fn prepare(folder: &Path, name: &str, map: &[u8], ports: [u16; 2], password: &str) -> Result<()> {
    let user = folder.join("UserData");
    fs::create_dir_all(user.join("Config"))?;
    fs::create_dir_all(user.join("Maps/MatchSettings"))?;
    let file = keep_map(folder, map)?;
    fs::write(user.join("Config/gearbox.txt"), configuration(name, ports, password))?;
    fs::write(user.join("Maps/MatchSettings/gearbox.txt"), match_settings(&file))?;
    Ok(())
}

/// Write a map where the server looks for maps, and return its name there.
fn keep_map(folder: &Path, map: &[u8]) -> Result<String> {
    let mut hasher = DefaultHasher::new();
    map.hash(&mut hasher);
    let file = format!("{:016x}.Map.Gbx", hasher.finish());
    fs::write(folder.join("UserData/Maps").join(&file), map)?;
    Ok(file)
}

fn run(program: &Path, folder: &Path, name: &str) -> Result<Child> {
    let place = workplace(program, folder)?;
    let option = |name: &str, value: &std::ffi::OsStr| {
        let mut option = OsString::from(format!("/{name}="));
        option.push(value);
        option
    };
    Command::new(place.join(PROGRAM))
        .current_dir(&place)
        .args(["/nodaemon", "/lan", "/title=Trackmania", "/dedicated_cfg=gearbox.txt"])
        .arg("/game_settings=MatchSettings/gearbox.txt")
        .arg(option("servername", name.as_ref()))
        .arg(option("userdir", folder.join("UserData").as_os_str()))
        .env_remove("LD_PRELOAD")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("starting Trackmania's server")
}

/// The program writes next to itself, so it runs from our folder where links make that possible.
#[cfg(unix)]
fn workplace(program: &Path, folder: &Path) -> Result<PathBuf> {
    let program = program.canonicalize()?;
    for part in [PROGRAM, PACKS] {
        std::os::unix::fs::symlink(program.join(part), folder.join(part))?;
    }
    Ok(folder.to_path_buf())
}

#[cfg(not(unix))]
fn workplace(program: &Path, _: &Path) -> Result<PathBuf> {
    Ok(program.to_path_buf())
}

fn configuration(name: &str, [port, remote_port]: [u16; 2], password: &str) -> String {
    let name = remote::escaped(name);
    let level = |level: &str| format!("<level><name>{level}</name><password>{password}</password></level>");
    let levels = ["SuperAdmin", "Admin", "User"].map(level).concat();
    format!(
        r#"<?xml version="1.0" encoding="utf-8" ?>
<dedicated>
<authorization_levels>{levels}</authorization_levels>
<masterserver_account><login></login><password></password></masterserver_account>
<server_options><name>{name}</name><max_players>32</max_players><max_spectators>32</max_spectators>
<ladder_mode>forced</ladder_mode><allow_map_download>True</allow_map_download></server_options>
<system_config><connection_uploadrate>102400</connection_uploadrate>
<connection_downloadrate>102400</connection_downloadrate>
<server_port>{port}</server_port><xmlrpc_port>{remote_port}</xmlrpc_port>
<xmlrpc_allowremote>False</xmlrpc_allowremote></system_config>
</dedicated>
"#
    )
}

fn match_settings(map: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8" ?>
<playlist><gameinfos><game_mode>0</game_mode><script_name>{MODE}</script_name></gameinfos>
<mode_script_settings><setting name="S_TimeLimit" type="integer" value="-1"/></mode_script_settings>
<startindex>0</startindex><map><file>{map}</file></map></playlist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_can_not_change_the_configuration() {
        let configuration = configuration("<b> & co", [2350, 5000], "secret");
        assert!(configuration.contains("<name>&lt;b&gt; &amp; co</name>"));
        assert!(configuration.contains("<server_port>2350</server_port>"));
        assert!(!configuration.contains("<password>SuperAdmin"));
    }

    #[test]
    fn a_folder_without_the_program_is_refused() {
        let error = Dedicated::start(Path::new("/nowhere"), "me", b"").err().unwrap();
        assert!(error.to_string().contains("/nowhere"));
    }
}
