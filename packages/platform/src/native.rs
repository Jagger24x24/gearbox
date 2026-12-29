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

/// Reads from the sites that [`crate::sites`] allows.
#[cfg(feature = "internet")]
pub mod internet {
    use std::sync::LazyLock;
    use std::time::Duration;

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

    /// Ask a site and wait for its answer.
    pub fn read(url: &str) -> Answer {
        match sites::nadeo(url) {
            Some(kind @ (Nadeo::Service | Nadeo::Core | Nadeo::Names | Nadeo::Account)) => {
                return super::nadeo::read(url, kind);
            }
            None if !sites::is_allowed(url) => return Err(format!("Gearbox doesn't read {url}")),
            _ => {}
        }
        let mut response = AGENT.get(url).call().map_err(|error| error.to_string())?;
        let content = response.body_mut().with_config().limit(LARGEST_ANSWER).read_to_vec();
        Ok((response.status().as_u16(), content.map_err(|error| error.to_string())?))
    }

    pub use super::nadeo::has_account;

    /// Ask a site, and hand its answer to `then` on another thread.
    pub fn ask(url: String, then: impl FnOnce(Answer) + Send + 'static) {
        std::thread::spawn(move || then(read(&url)));
    }
}

pub mod dirs {
    pub use dirs::{cache_dir, config_dir, data_dir, document_dir, download_dir, home_dir};
    pub use std::env::temp_dir;
}

pub use std::{thread, time};
