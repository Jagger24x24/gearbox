//! The way from the mixer to the browser's speakers: a ring of samples that the page reads from.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Result;
use gearbox_platform::{page, thread};

use crate::mixer::Mixer;

const CHANNELS: usize = 2;
const RATE: u32 = 48_000;
/// How many frames fit into the ring, about a sixth of a second. A power of two.
const LENGTH: usize = 1 << 13;
/// How many frames to stay ahead, which is how late the sound is: a twentieth of a second.
const AHEAD: u32 = RATE / 20;
/// How many frames to mix at a time.
const STEP: usize = 256;

/// Shared with the page, which reads the numbers in this order.
#[repr(C)]
struct Ring {
    /// How many frames were ever written, and read.
    written: AtomicU32,
    read: AtomicU32,
    /// The bits of the samples.
    samples: [AtomicU32; LENGTH * CHANNELS],
}

static RING: Ring = Ring {
    written: AtomicU32::new(0),
    read: AtomicU32::new(0),
    samples: [const { AtomicU32::new(0) }; LENGTH * CHANNELS],
};

/// Dropping them ends the sound.
pub struct Speakers(Arc<AtomicBool>);

impl Drop for Speakers {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

pub fn open(mixer: Arc<Mutex<Mixer>>) -> Result<Speakers> {
    let is_open = Arc::new(AtomicBool::new(true));
    let stays_open = is_open.clone();
    thread::spawn(move || {
        while stays_open.load(Ordering::Relaxed) {
            fill(&mixer);
            thread::sleep(Duration::from_millis(4));
        }
    });
    let place = &raw const RING as usize;
    page::send("speakers", &[("place", place.into()), ("length", LENGTH.into()), ("rate", RATE.into())]);
    Ok(Speakers(is_open))
}

/// Mix until the ring is far enough ahead.
fn fill(mixer: &Mutex<Mixer>) {
    let mut mixed = [0.0; STEP * CHANNELS];
    let mut written = RING.written.load(Ordering::Relaxed);
    while written.wrapping_sub(RING.read.load(Ordering::Acquire)) < AHEAD {
        mixer.lock().unwrap_or_else(PoisonError::into_inner).fill(&mut mixed, CHANNELS, RATE);
        for (frame, sides) in mixed.chunks_exact(CHANNELS).enumerate() {
            let place = (written as usize + frame) % LENGTH * CHANNELS;
            for (side, sample) in sides.iter().enumerate() {
                RING.samples[place + side].store(sample.to_bits(), Ordering::Relaxed);
            }
        }
        written = written.wrapping_add(STEP as u32);
        RING.written.store(written, Ordering::Release);
    }
}
