//! Memory that is not needed any more.

/// Give back what was freed. Loading a map takes gigabytes for a moment, and the allocator of Linux
/// keeps most of them for later.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn give_back() {
    unsafe extern "C" {
        fn malloc_trim(kept: usize) -> i32;
    }
    // SAFETY: It is part of glibc, may be called at any time, and only touches memory that is free.
    unsafe { malloc_trim(0) };
}

/// Other systems do this on their own.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn give_back() {}
