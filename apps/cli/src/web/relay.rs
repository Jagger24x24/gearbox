//! Passes on what the sites of plugins answer. A page may not read other sites by itself, and the
//! answers are kept, so that the sites aren't asked for the same again and again. Nadeo's servers are
//! asked with the user's service account, which the page never sees.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gearbox_platform::sites::{self, UNREACHABLE};
use gearbox_platform::{dirs, internet, own_server};
use sha2::{Digest, Sha256};

/// Lists and plugins change, so they are soon asked for again.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// Pictures don't. After this time files nobody asked for again are thrown away as well.
const LONGEST: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub struct Relay {
    folder: Option<PathBuf>,
    ask: fn(&str) -> internet::Answer,
}

impl Relay {
    pub fn open() -> Self {
        let folder = dirs::cache_dir().map(|cache| cache.join("gearbox").join("web"));
        if let Some(folder) = &folder {
            throw_away_old(folder);
        }
        Self { folder, ask: internet::read }
    }

    /// The answer of a site, by its address as a part of another one. Only for the sites
    /// of plugins and what the player reads from Nadeo.
    pub fn answer(&self, encoded: &str) -> Option<(u16, Vec<u8>)> {
        let url = sites::decode(encoded).filter(|url| is_readable(url))?;
        // The user's own server is near, and its rankings change.
        if own_server::is_set() && sites::nadeo(&url).is_some() {
            return Some((self.ask)(&url).unwrap_or_else(|reason| (UNREACHABLE, reason.into_bytes())));
        }
        let file = self.folder.as_ref().map(|folder| folder.join(name(&url)));
        let kept = file.as_deref().and_then(read_kept);
        if let Some((content, age)) = &kept
            && *age < if is_picture(content) { LONGEST } else { FRESH }
        {
            return Some((200, content.clone()));
        }
        match (self.ask)(&url) {
            Ok((200, content)) => {
                if let Some(file) = &file
                    && let Err(error) = keep(file, &content)
                {
                    eprintln!("keeping {url}: {error}");
                }
                Some((200, content))
            }
            Ok(refusal) => Some(refusal),
            // An old answer is better than none.
            Err(reason) => {
                Some(kept.map_or_else(|| (UNREACHABLE, reason.into_bytes()), |(content, _)| (200, content)))
            }
        }
    }
}

fn is_readable(url: &str) -> bool {
    sites::is_allowed(url) || sites::nadeo(url).is_some()
}

fn name(url: &str) -> String {
    Sha256::digest(url).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A kept answer and its age.
fn read_kept(file: &Path) -> Option<(Vec<u8>, Duration)> {
    let written = fs::metadata(file).ok()?.modified().ok()?;
    let age = SystemTime::now().duration_since(written).unwrap_or_default();
    Some((fs::read(file).ok()?, age))
}

/// Another request may read the file at the same time, so it only appears once it is complete.
fn keep(file: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let unfinished = file.with_extension(format!("{:?}", std::thread::current().id()));
    fs::write(&unfinished, content)?;
    fs::rename(&unfinished, file)
}

fn is_picture(content: &[u8]) -> bool {
    [&b"\x89PNG"[..], b"\xff\xd8\xff", b"RIFF", b"DDS ", b"GIF8"]
        .iter()
        .any(|start| content.starts_with(start))
}

fn throw_away_old(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let written = entry.metadata().and_then(|about| about.modified());
        let age = written.ok().and_then(|time| SystemTime::now().duration_since(time).ok());
        if age.is_some_and(|age| age > LONGEST) {
            // What stays is only in the way.
            _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ASKED: AtomicUsize = AtomicUsize::new(0);

    fn site(url: &str) -> internet::Answer {
        ASKED.fetch_add(1, Ordering::Relaxed);
        match url {
            "https://openplanet.dev/list" => Ok((200, b"[]".to_vec())),
            "https://openplanet.dev/none" => Ok((404, Vec::new())),
            _ => Err("no network".into()),
        }
    }

    #[test]
    fn answers_are_kept_and_outlive_the_network() {
        let folder = std::env::temp_dir().join(format!("gearbox-relay-{}", std::process::id()));
        let relay = |ask| Relay { folder: Some(folder.clone()), ask };
        let get = |relay: &Relay, url: &str| relay.answer(&sites::encode(url));
        let online = relay(site);
        for _ in 0..3 {
            assert_eq!(get(&online, "https://openplanet.dev/list"), Some((200, b"[]".to_vec())));
        }
        assert_eq!(ASKED.load(Ordering::Relaxed), 1);
        assert_eq!(get(&online, "https://openplanet.dev/none"), Some((404, Vec::new())));
        assert_eq!(get(&online, "https://openplanet.dev/x"), Some((UNREACHABLE, b"no network".to_vec())));
        // Once it is old, the site is asked again, but it can't answer.
        let file = fs::File::options().write(true).open(folder.join(name("https://openplanet.dev/list")));
        file.unwrap().set_modified(SystemTime::now() - 2 * FRESH).unwrap();
        let offline = relay(|_| Err("no network".into()));
        assert_eq!(get(&offline, "https://openplanet.dev/list"), Some((200, b"[]".to_vec())));
        for url in ["https://example.com/", "http://openplanet.dev/", "file:///etc/passwd"] {
            assert_eq!(get(&online, url), None, "{url}");
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
