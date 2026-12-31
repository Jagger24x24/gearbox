mod fetch;
pub mod fs;
pub mod internet;
mod memory;
pub mod own_server;
pub mod page;
pub mod thread;

pub mod time {
    pub use web_time::*;
}

/// The hours and minutes where the user is.
pub fn time_of_day() -> [u32; 2] {
    let now = js_sys::Date::new_0();
    [now.get_hours(), now.get_minutes()]
}

/// How far the clock on the wall is ahead of the one in Greenwich, in seconds.
pub fn clock_offset() -> i64 {
    -(js_sys::Date::new_0().get_timezone_offset() * 60.0) as i64
}

/// The folders of the browser's own files.
pub mod dirs {
    use std::path::PathBuf;

    use super::fs::KEPT;

    pub fn config_dir() -> Option<PathBuf> {
        Some([KEPT, "config"].iter().collect())
    }

    pub fn data_dir() -> Option<PathBuf> {
        Some([KEPT, "data"].iter().collect())
    }

    pub fn cache_dir() -> Option<PathBuf> {
        Some("/cache".into())
    }

    pub fn temp_dir() -> PathBuf {
        "/tmp".into()
    }

    pub fn download_dir() -> Option<PathBuf> {
        Some("/Downloads".into())
    }

    pub fn document_dir() -> Option<PathBuf> {
        None
    }

    pub fn home_dir() -> Option<PathBuf> {
        None
    }
}
