//! A private server that takes the place of Nadeo's: players, tracks, records, rankings, rooms and cups.
//!
//! It answers the addresses that the game's own scripts ask, so the menus need nothing new. A run only
//! counts once the server has driven it again and reached the finish itself.

mod answers;
mod check;
mod clubs;
mod cups;
mod days;
mod events;
mod http;
mod nadeo;
mod rooms;
mod search;
mod store;
mod tracks;

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use gearbox_packs::install::Game;

use check::Referee;
use clubs::Club;
use cups::Cups;
use nadeo::Nadeo;
use rooms::Rooms;
use search::Search;
use store::{Player, Store};
use tracks::{Track, Tracks};

const PORT: u16 = 8340;
/// What players have to know to get an account.
const PASSWORD_VARIABLE: &str = "GEARBOX_SERVER_PASSWORD";

const USAGE: &str =
    "usage: gearbox server [DIR] [--find] [--club NAME] [--tag TAG] [--listen ADDRESS] [--port N]

  DIR is where players, records and tracks are kept: ~/.local/share/gearbox/server unless given.
  Folders with tracks in DIR/tracks are campaigns of their own, beside the season's.

  --find               look for tracks that the server doesn't have when somebody plays them: on Nadeo's
                       servers if ~/tm_service.env has a service account, else on TrackmaniaExchange.
                       With the account the menus also have Nadeo's campaigns, weekly tracks,
                       tracks of the day, clubs and events.
  --listen 0.0.0.0     let other computers in. This needs a password, in GEARBOX_SERVER_PASSWORD.
  --club NAME          what the club of all players is called: 'This server' unless given.
  --tag TAG            its tag, which players can wear in front of their names: HERE unless given.
                       Colors work as in names, like '$f00RED'.
  --port N             8340 unless given. Rooms use the 16 ports after it, over TCP and UDP.

Players name the server in ~/.config/gearbox/server.env:

  ADDRESS=http://192.168.1.2:8340
  PASSWORD=the server's password";

pub struct Server {
    tracks: Arc<Tracks>,
    store: Store,
    referee: Referee,
    rooms: Rooms,
    cups: Cups,
    password: String,
    club: Club,
    /// Looks for tracks that aren't here, if the owner wants that.
    search: Option<Search>,
    /// Tells the campaigns of Nadeo, if the owner wants that and has an account.
    nadeo: Option<Nadeo>,
}

impl Server {
    /// A track that somebody plays, from the internet if it isn't here.
    fn track(&self, uid: &str) -> Option<Arc<Track>> {
        self.tracks.get(uid).or_else(|| self.search.as_ref()?.find(&self.tracks, uid))
    }

    /// The tag in front of a player's name, or nothing.
    fn tag_of(&self, player: &Player) -> &str {
        if player.wears_tag { &self.club.tag } else { "" }
    }
}

pub fn main(args: Vec<String>, game: Option<&Path>) -> Result<()> {
    let mut folder = gearbox_packs::install::data_dir().join("server");
    let (mut listen, mut port) = (IpAddr::V4(Ipv4Addr::LOCALHOST), PORT);
    let mut club = Club::default();
    let mut search = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--find" => search = Some(Search::new()),
            "--club" => club.name = args.next().context("--club needs a name")?,
            "--tag" => club.tag = clubs::tag(&args.next().context("--tag needs a tag")?)?,
            "--listen" => listen = args.next().context("--listen needs an address")?.parse()?,
            "--port" => port = args.next().context("--port needs a number")?.parse()?,
            _ if arg.starts_with('-') => bail!("{USAGE}"),
            _ => folder = PathBuf::from(arg),
        }
    }
    let password = std::env::var(PASSWORD_VARIABLE).unwrap_or_default();
    ensure!(
        listen.is_loopback() || !password.is_empty(),
        "others could reach this server, so set a password in {PASSWORD_VARIABLE}"
    );
    let game = Game::locate(game)?;
    let packs = Arc::new(game.open()?);
    let tracks = Arc::new(Tracks::open(&packs, &folder)?);
    println!("{} tracks in {} campaigns", tracks.count(), tracks.campaigns.len());
    if let Some(search) = &search {
        println!("Other tracks come from {}", search.places());
    }
    // Rooms are where the server is, but only have addresses of the older kind.
    let rooms_at = match listen {
        IpAddr::V4(address) => address,
        IpAddr::V6(address) if address.is_loopback() => Ipv4Addr::LOCALHOST,
        IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
    };
    let server = Arc::new(Server {
        rooms: Rooms::new(game.packs, rooms_at, port.saturating_add(1)),
        cups: Cups::open(&folder)?,
        store: Store::open(&folder)?,
        referee: Referee::new(packs, tracks.clone()),
        tracks,
        password,
        club,
        nadeo: search.as_ref().and_then(|_| Nadeo::open(&folder)),
        search,
    });
    let host = server.clone();
    std::thread::spawn(move || Rooms::tend(&host));
    http::serve(&server, (listen, port).into())
}
