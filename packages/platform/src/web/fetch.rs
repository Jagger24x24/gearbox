//! Reads from the server that the page came from.
//!
//! One worker does this for all the others, in pieces: browsers hold on to files that a worker reads
//! whole for much longer than they are needed, which takes gigabytes for a few tracks.

use std::collections::HashMap;
use std::io::{Error, ErrorKind, Result};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use wasm_bindgen::prelude::wasm_bindgen;

use super::{page, thread::Slot};

const FOUND: u16 = 200;
const MISSING: u16 = 404;

/// What to do with the status and the content of an answer.
type Then = Box<dyn FnOnce(u16, Vec<u8>) + Send>;

/// A file on its way.
struct Reading {
    content: Vec<u8>,
    then: Then,
}

static READINGS: Mutex<Option<HashMap<u32, Reading>>> = Mutex::new(None);
static NEXT: AtomicU32 = AtomicU32::new(0);

fn readings() -> MutexGuard<'static, Option<HashMap<u32, Reading>>> {
    READINGS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ask for a file. The reading worker calls `then` once it is here, and waits for it to return.
pub fn ask(address: &str, then: impl FnOnce(u16, Vec<u8>) + Send + 'static) {
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let reading = Reading { content: Vec::new(), then: Box::new(then) };
    readings().get_or_insert_default().insert(number, reading);
    page::send("read", &[("number", number.into()), ("address", address.into())]);
}

/// Read a file and wait for it, which only workers may do.
pub fn read(address: &str) -> Result<Vec<u8>> {
    let done = Slot::new();
    let filled = done.clone();
    ask(address, move |status, content| filled.fill((status, content)));
    match done.take() {
        (FOUND, content) => Ok(content),
        (MISSING, _) => Err(Error::new(ErrorKind::NotFound, address.to_owned())),
        (status, _) => Err(Error::other(format!("{address}: status {status}"))),
    }
}

/// The reading worker has the next piece of a file.
#[wasm_bindgen]
pub fn piece_arrived(number: u32, piece: &[u8]) {
    if let Some(reading) = readings().as_mut().and_then(|readings| readings.get_mut(&number)) {
        reading.content.extend_from_slice(piece);
    }
}

/// The reading worker has all of a file, or none of it if `status` says so.
#[wasm_bindgen]
pub fn reading_ended(number: u32, status: u16) {
    let ended = readings().as_mut().and_then(|readings| readings.remove(&number));
    if let Some(reading) = ended {
        (reading.then)(status, reading.content);
    }
}
