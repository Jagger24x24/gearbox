/// The hours and minutes where the user is.
pub fn time_of_day() -> [u32; 2] {
    use chrono::Timelike;
    let now = chrono::Local::now();
    [now.hour(), now.minute()]
}

/// How far the clock on the wall is ahead of the one in Greenwich, in seconds.
pub fn clock_offset() -> i64 {
    chrono::Local::now().offset().local_minus_utc().into()
}

pub mod fs {
    use std::path::Path;

    pub use std::fs::*;

    pub fn is_file(path: impl AsRef<Path>) -> bool {
        path.as_ref().is_file()
    }

    pub fn is_dir(path: impl AsRef<Path>) -> bool {
        path.as_ref().is_dir()
    }
}

#[cfg(feature = "internet")]
mod nadeo;

/// The user's private server, which takes the place of Nadeo's.
#[cfg(feature = "internet")]
pub mod own_server;

/// Reads from the sites that [`crate::sites`] allows.
#[cfg(feature = "internet")]
pub mod internet {
    use std::sync::LazyLock;
    use std::time::Duration;

    use super::{nadeo, own_server};
    use crate::sites::{self, LARGEST_ANSWER, Nadeo};

    const PATIENCE: Duration = Duration::from_secs(60);

    static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .http_status_as_error(false)
            .timeout_global(Some(PATIENCE))
            .user_agent("gearbox-player")
            .build();
        config.into()
    });

    /// The status and the content of the answer, or why there is none.
    pub type Answer = Result<(u16, Vec<u8>), String>;

    /// Ask a site and wait for its answer. The user's own server answers for Nadeo, if there is one.
    pub fn read(url: &str) -> Answer {
        match sites::nadeo(url) {
            Some(kind) if own_server::is_set() => own_server::read(url, kind),
            _ => read_outside(url),
        }
    }

    /// Ask a site itself, even if the user has a server of their own.
    pub fn read_outside(url: &str) -> Answer {
        match sites::nadeo(url) {
            Some(kind @ (Nadeo::Service | Nadeo::Core | Nadeo::Names | Nadeo::Account)) => {
                return nadeo::read(url, kind);
            }
            None if !sites::is_allowed(url) => return Err(format!("Gearbox doesn't read {url}")),
            _ => {}
        }
        let mut response = AGENT.get(url).call().map_err(|error| error.to_string())?;
        let content = response.body_mut().with_config().limit(LARGEST_ANSWER).read_to_vec();
        Ok((response.status().as_u16(), content.map_err(|error| error.to_string())?))
    }

    /// Have the user's own server do something, like letting them into a room. Nadeo never hears that.
    pub fn order(url: &str) -> Answer {
        match url.strip_prefix("https://").filter(|_| sites::is_order(url) && own_server::is_set()) {
            Some(address) => own_server::ask(&format!("/nadeo/{address}"), Some("")),
            None => Err("this needs a server of your own".into()),
        }
    }

    /// Whether there is an account to ask Nadeo's servers with, or those that take their place.
    pub fn has_account() -> bool {
        own_server::is_set() || nadeo::has_account()
    }

    /// Whether there is a service account for Nadeo's own servers.
    pub fn has_nadeo_account() -> bool {
        nadeo::has_account()
    }

    /// Ask a site, and hand its answer to `then` on another thread.
    pub fn ask(url: String, then: impl FnOnce(Answer) + Send + 'static) {
        std::thread::spawn(move || then(read(&url)));
    }
}

#[cfg(not(target_os = "android"))]
pub mod dirs {
    pub use dirs::{cache_dir, config_dir, data_dir, document_dir, download_dir, home_dir};
    pub use std::env::temp_dir;
}

/// An app on a phone has one folder for everything, laid out as in a browser.
#[cfg(target_os = "android")]
pub mod dirs {
    use std::path::PathBuf;
    use std::sync::OnceLock;

    static HOME: OnceLock<PathBuf> = OnceLock::new();

    /// Tell which folder that is, before anything asks for one of the others.
    pub fn set_home(folder: PathBuf) {
        _ = HOME.set(folder);
    }

    pub fn home_dir() -> Option<PathBuf> {
        HOME.get().cloned()
    }

    fn inside(name: &str) -> Option<PathBuf> {
        Some(HOME.get()?.join(name))
    }

    pub fn config_dir() -> Option<PathBuf> {
        inside("kept/config")
    }

    pub fn data_dir() -> Option<PathBuf> {
        inside("kept/data")
    }

    pub fn cache_dir() -> Option<PathBuf> {
        inside("cache")
    }

    pub fn document_dir() -> Option<PathBuf> {
        inside("Documents")
    }

    pub fn download_dir() -> Option<PathBuf> {
        inside("Downloads")
    }

    pub fn temp_dir() -> PathBuf {
        inside("temporary").unwrap_or_else(std::env::temp_dir)
    }
}

pub use std::{thread, time};
