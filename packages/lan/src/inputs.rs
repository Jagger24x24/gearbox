//! What a driver pressed in each tick, as clients tell the server.

use anyhow::{Result, ensure};
use gearbox_gbx::inputs::TickInput;

use crate::bits::{Reader, Writer};

const TICK_MS: u32 = 10;
/// More don't fit into one message.
pub const MOST_TICKS: usize = 121;
const NEVER: u64 = u32::MAX as u64;
/// The lowest bits of the buttons say what is steered.
const DRIVES: u64 = 2;
const KIND: u64 = 0x1f;
const BUTTON_BITS: u32 = 34;
/// The only buttons that a short update can change.
const QUICK_BUTTONS: u64 = 3 << 5;
/// Those that stay pressed when a tick says that nothing changed.
const HELD: u64 = 0x07ff_ffef;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Press {
    #[default]
    Nothing,
    /// Back to the last checkpoint.
    Respawn,
    /// Back to the start.
    Restart,
}

impl Press {
    fn bits(self) -> u64 {
        match self {
            Self::Nothing => 0,
            Self::Respawn => 1 << 31,
            Self::Restart => 1 << 32,
        }
    }

    fn read(buttons: u64) -> Self {
        [Self::Restart, Self::Respawn]
            .into_iter()
            .find(|press| buttons & press.bits() != 0)
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tick {
    pub input: TickInput,
    pub press: Press,
}

/// Write the ticks from `first`, a time of the server's clock.
pub fn write(first: u32, ticks: &[Tick]) -> Vec<u8> {
    let mut bits = Writer::default();
    // Nothing was received that this could be told apart from.
    bits.number(NEVER, 32).bit(false).number(u64::from(first), 32);
    bits.number(0, 7 + 8 + 32).number(ticks.len() as u64, 7);
    let mut last: Option<(u64, TickInput)> = None;
    for tick in ticks {
        let buttons = DRIVES | tick.press.bits();
        let is_same = last.is_some_and(|(last, _)| last & HELD == buttons);
        bits.bit(is_same);
        if !is_same {
            bits.bit(false).number(buttons, BUTTON_BITS);
        }
        // The mouse doesn't move.
        bits.bit(last.is_some());
        if last.is_none() {
            bits.number(0, 32);
        }
        let is_same = last.is_some_and(|(_, last)| last == tick.input);
        bits.bit(is_same);
        if !is_same {
            bits.number(u64::from(tick.input.steer as u8), 8).bit(tick.input.gas).bit(tick.input.brake);
        }
        last = Some((buttons, tick.input));
    }
    bits.number(0, 1 + 32).number(0, 32 + 1);
    bits.finish()
}

/// Read the time of the first tick, and all of them.
pub fn read(data: &[u8]) -> Result<(u32, Vec<Tick>)> {
    let mut bits = Reader::new(data);
    let received = bits.number(32)? as u32;
    let first =
        if bits.bit()? { received.wrapping_add(bits.number(10)? as u32) } else { bits.number(32)? as u32 };
    let answers = bits.number(7)?;
    ensure!(answers == 0 && bits.number(8)? == 0, "a driver answers what was never asked");
    bits.number(32)?;
    let count = bits.number(7)? as usize;
    let (mut buttons, mut input) = (0, TickInput::default());
    let mut ticks = Vec::with_capacity(count);
    for _ in 0..count {
        buttons = if bits.bit()? {
            buttons & HELD
        } else if bits.bit()? {
            buttons & HELD & !QUICK_BUTTONS | bits.number(2)? << 5
        } else {
            bits.number(BUTTON_BITS)?
        };
        if !bits.bit()? {
            bits.number(32)?;
        }
        ensure!(buttons & KIND == DRIVES, "a driver steers something else than a car");
        if !bits.bit()? {
            input = TickInput { steer: bits.number(8)? as u8 as i8, gas: bits.bit()?, brake: bits.bit()? };
        }
        ticks.push(Tick { input, press: Press::read(buttons) });
    }
    Ok((first, ticks))
}

/// When the tick with this place in the list is.
pub fn tick_time(first: u32, place: usize) -> u32 {
    first.wrapping_add(place as u32 * TICK_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_are_read_as_they_were_written() {
        let tick = |steer, gas, press| Tick { input: TickInput { steer, gas, brake: !gas }, press };
        let ticks = [
            tick(0, true, Press::Nothing),
            tick(0, true, Press::Nothing),
            tick(-127, true, Press::Respawn),
            tick(-127, true, Press::Nothing),
            tick(64, false, Press::Restart),
            tick(64, false, Press::Restart),
        ];
        let written = write(123_450, &ticks);
        assert_eq!(read(&written).unwrap(), (123_450, ticks.to_vec()));
        assert!(read(&written[..12]).is_err());
        assert_eq!(tick_time(123_450, 2), 123_470);
    }
}
