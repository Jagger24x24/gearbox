//! Reads from other sites. Pages may not do that by themselves, so the server that the page came from
//! passes the answers on.

use crate::sites::{RELAY, UNREACHABLE, encode};

/// The status and the content of the answer, or why there is none.
pub type Answer = Result<(u16, Vec<u8>), String>;

/// Whether there is an account to ask Nadeo with. Only the server of the page knows, once it is asked.
pub fn has_account() -> bool {
    true
}

/// Ask a site and wait for its answer, which only workers may do.
pub fn read(url: &str) -> Answer {
    let done = super::thread::Slot::new();
    let filled = done.clone();
    ask(url.to_owned(), move |answer| filled.fill(answer));
    done.take()
}

/// Rooms need connections that pages may not open, and nothing else changes from here.
pub fn order(_url: &str) -> Answer {
    Err("browsers play alone".into())
}

/// Ask a site, and hand its answer to `then` on another thread.
pub fn ask(url: String, then: impl FnOnce(Answer) + Send + 'static) {
    super::fetch::ask(&format!("{RELAY}{}", encode(&url)), move |status, content| {
        then(match status {
            0 => Err("the server of this page doesn't answer".into()),
            UNREACHABLE => Err(String::from_utf8_lossy(&content).into_owned()),
            _ => Ok((status, content)),
        });
    });
}
