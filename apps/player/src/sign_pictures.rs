//! The pictures on signs that a map's author keeps on a website.
//!
//! The map says what each picture must contain, so nothing else is ever kept.

use gearbox_platform::time::Instant;
use gearbox_platform::{fs, thread};
use std::collections::{BTreeMap, VecDeque};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, mpsc};
use std::time::Duration;

use anyhow::{Result, ensure};
use gearbox_gbx::Map;
use gearbox_gbx::map::OutsideFile;
use gearbox_packs::install;
use sha2::{Digest, Sha256};
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// The largest picture or video that is kept, in bytes.
const LARGEST_PICTURE: u64 = 32 << 20;
/// How long one picture may take.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long a track waits for its pictures. Later ones show the next time.
const LONGEST_WAIT: Duration = Duration::from_secs(8);
const MOST_AT_ONCE: usize = 8;

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(PATIENCE))
        .timeout_connect(Some(Duration::from_secs(4)))
        // Another computer would look up the addresses, out of reach of `PublicOnly`.
        .proxy(None)
        .user_agent("gearbox-player")
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::default(), PublicOnly::default())
});

/// Finds only addresses on the internet, so that a map can't reach into the player's own network.
#[derive(Debug, Default)]
struct PublicOnly(Inner);

#[derive(Default)]
struct Inner(DefaultResolver);

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("DefaultResolver")
    }
}

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.0.resolve(uri, config, timeout)?;
        if found.iter().all(|address| is_public(address.ip())) {
            Ok(found)
        } else {
            Err(ureq::Error::HostNotFound)
        }
    }
}

fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [first, second, ..] = address.octets();
            let is_shared = first == 100 && (64..128).contains(&second);
            let is_for_tests = first == 198 && matches!(second, 18 | 19);
            !(address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_documentation()
                || is_shared
                || is_for_tests
                || first == 0
                || first >= 224)
        }
        IpAddr::V6(address) => {
            let [first, second, ..] = address.segments();
            // Some of the public addresses lead on to others.
            let is_tunnel = first == 0x2002 || (first == 0x2001 && second < 0x0200);
            first & 0xE000 == 0x2000 && !is_tunnel
        }
    }
}

/// Download the pictures of a map that are not on this computer yet.
pub fn fetch(packs: &Path, map: &Map) {
    let known = install::downloaded_pictures(packs, &map.outside_files);
    let missing = map
        .outside_files
        .iter()
        .filter(|(path, file)| file.url.starts_with("http") && !known.contains_key(*path));
    // Many paths can lead to the same picture.
    let missing: BTreeMap<_, _> = missing.map(|(_, file)| (file.checksum, file.clone())).collect();
    let missing: VecDeque<OutsideFile> = missing.into_values().collect();
    let mut left = missing.len();
    let missing = Arc::new(Mutex::new(missing));
    let (done, results) = mpsc::channel();
    for _ in 0..left.min(MOST_AT_ONCE) {
        let (missing, done) = (missing.clone(), done.clone());
        thread::spawn(move || {
            let next = || missing.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
            while let Some(file) = next() {
                if let Err(error) = download(&file) {
                    gearbox_platform::log!("sign picture {}: {error:#}", file.url);
                }
                // Nobody waits for the late ones.
                _ = done.send(());
            }
        });
    }
    let end = Instant::now() + LONGEST_WAIT;
    while left > 0 && results.recv_timeout(end.saturating_duration_since(Instant::now())).is_ok() {
        left -= 1;
    }
}

fn download(file: &OutsideFile) -> Result<()> {
    let mut answer = AGENT.get(&file.url).call()?;
    let picture = answer.body_mut().with_config().limit(LARGEST_PICTURE).read_to_vec()?;
    keep(&install::sign_picture(&file.checksum), &file.checksum, &picture)
}

/// Keep a picture if it is the one that the map's author chose.
fn keep(place: &Path, checksum: &[u8; 32], picture: &[u8]) -> Result<()> {
    ensure!(Sha256::digest(picture).as_slice() == checksum, "the site has another picture now");
    if let Some(folder) = place.parent() {
        fs::create_dir_all(folder)?;
    }
    // Only whole files get the name.
    let unfinished = place.with_extension(format!("{:?}", thread::current().id()));
    fs::write(&unfinished, picture)?;
    Ok(fs::rename(unfinished, place)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_internet_is_reached() {
        for address in ["1.1.1.1", "100.63.0.1", "151.101.0.1", "2606:4700::1111"] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.1",
            "64:ff9b::a00:1",
            "2002:a00:1::",
            "2001::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
        for url in ["http://127.0.0.1:9/", "http://localhost:9/", "http://[::1]:9/"] {
            assert!(matches!(AGENT.get(url).call(), Err(ureq::Error::HostNotFound)), "{url}");
        }
    }

    #[test]
    fn only_the_chosen_picture_is_kept() {
        let folder = std::env::temp_dir().join(format!("gearbox-signs-{}", std::process::id()));
        let place = folder.join("picture");
        let checksum: [u8; 32] = Sha256::digest(b"chosen").into();
        assert!(keep(&place, &checksum, b"another").is_err() && !place.exists());
        keep(&place, &checksum, b"chosen").unwrap();
        assert_eq!(std::fs::read(&place).unwrap(), b"chosen");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
