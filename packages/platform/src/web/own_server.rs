//! The server of the page asks the user's private server, if there is one, so the page doesn't know about it.

use super::internet::Answer;

const MISSING: &str = "pages have no private server";

pub fn is_set() -> bool {
    false
}

pub fn join(_name: &str, _zone: &str) -> Result<String, String> {
    Err(MISSING.into())
}

pub fn ask(_path: &str, _sent: Option<&str>) -> Answer {
    Err(MISSING.into())
}

pub fn host() -> Result<&'static str, String> {
    Err(MISSING.into())
}
