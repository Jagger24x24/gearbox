//! What the library that draws plugins' windows expects from the system. It is written in C++, and
//! browsers have none of C's own functions. Elsewhere this is empty.
//!
//! `apps/player/web/build.sh` tells the compiler of that library to use the declarations in `include`.

#[cfg(any(target_arch = "wasm32", test))]
mod numbers;

#[cfg(target_arch = "wasm32")]
mod library {
    use std::alloc::{Layout, alloc, dealloc};
    use std::ffi::{CStr, c_char, c_int, c_void};

    use super::numbers;

    /// Room before every piece of memory for its size, which also keeps the piece aligned.
    const HEAD: usize = 16;

    fn layout(size: usize) -> Option<Layout> {
        Layout::from_size_align(size.checked_add(HEAD)?, HEAD).ok()
    }

    #[unsafe(no_mangle)]
    extern "C" fn malloc(size: usize) -> *mut c_void {
        let Some(layout) = layout(size) else { return std::ptr::null_mut() };
        // SAFETY: the layout is never empty, and the size fits in the head.
        unsafe {
            let memory = alloc(layout);
            if memory.is_null() {
                return std::ptr::null_mut();
            }
            memory.cast::<usize>().write(size);
            memory.add(HEAD).cast()
        }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn free(memory: *mut c_void) {
        if memory.is_null() {
            return;
        }
        // SAFETY: the memory comes from `malloc`, which wrote its size before it.
        unsafe {
            let memory = memory.cast::<u8>().sub(HEAD);
            if let Some(layout) = layout(memory.cast::<usize>().read()) {
                dealloc(memory, layout);
            }
        }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn browser_write_number(
        to: *mut u8,
        space: usize,
        number: f64,
        digits: c_int,
        kind: u8,
    ) -> usize {
        let text = numbers::write(number, digits.clamp(0, 60) as usize, kind.into());
        let length = text.len().min(space);
        // SAFETY: the caller has this much space.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), to, length) };
        length
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn browser_read_number(text: *const u8, length: usize) -> f64 {
        // SAFETY: the caller has read these letters already.
        numbers::read(unsafe { std::slice::from_raw_parts(text, length) })
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn browser_assert(claim: *const c_char, file: *const c_char, line: c_int) -> ! {
        // SAFETY: the compiler wrote both texts.
        let [claim, file] = [claim, file].map(|text| unsafe { CStr::from_ptr(text) }.to_string_lossy());
        panic!("{file}:{line}: {claim}");
    }
}
