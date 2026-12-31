//! Files, folders, threads and clocks. On a computer they are those of the standard library.
//! In a browser, where that has none, they do the same with what the browser offers.

#[cfg(not(target_arch = "wasm32"))]
mod native;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub use native::{clock_offset, dirs, fs, thread, time, time_of_day};
#[cfg(all(feature = "internet", not(target_arch = "wasm32")))]
pub use native::{internet, own_server};
#[cfg(target_arch = "wasm32")]
pub use web::{clock_offset, dirs, fs, internet, own_server, page, thread, time, time_of_day};

/// Tell whoever looks after the program: in the terminal, or in the browser's console.
#[macro_export]
macro_rules! log {
    ($($part:tt)*) => { $crate::log(&format!($($part)*)) };
}

pub fn log(message: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{message}");
    #[cfg(target_arch = "wasm32")]
    page::log(message);
}
