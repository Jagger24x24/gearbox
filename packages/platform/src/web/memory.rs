//! Memory for many threads. The standard allocator lets only one of them in at a time, which made loading
//! a map many times slower, so every thread has a store of small blocks of its own.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};

/// Small blocks have sizes of 16, 32, 64 and so on, up to 1024 bytes.
const SIZES: usize = 7;
const SMALLEST: usize = 16;
/// How much memory is cut into blocks at a time.
const SHEET: usize = 32 << 10;
/// How much free memory of each size a thread keeps before the others get it.
const MOST_FREE: usize = 256 << 10;

#[global_allocator]
static MEMORY: Memory = Memory;

struct Memory;

/// Free blocks of one size, each of which holds the place of the next.
#[derive(Clone, Copy)]
struct Free {
    first: *mut u8,
    count: usize,
}

const NONE: Free = Free { first: null_mut(), count: 0 };

thread_local! {
    static OWN: UnsafeCell<[Free; SIZES]> = const { UnsafeCell::new([NONE; SIZES]) };
}

/// Lists that threads had too much of. The first block of each holds the place of the next list too.
struct Spare {
    lists: UnsafeCell<[*mut u8; SIZES]>,
    is_locked: AtomicBool,
}

// SAFETY: The lists are only touched while `is_locked` is held.
unsafe impl Sync for Spare {}

static SPARE: Spare =
    Spare { lists: UnsafeCell::new([null_mut(); SIZES]), is_locked: AtomicBool::new(false) };

impl Spare {
    /// The lock is held for a few steps only, and the page's main thread never takes part.
    fn with<T>(&self, work: impl FnOnce(&mut [*mut u8; SIZES]) -> T) -> T {
        while self.is_locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err()
        {
            std::hint::spin_loop();
        }
        // SAFETY: Only one thread at a time gets here.
        let result = work(unsafe { &mut *self.lists.get() });
        self.is_locked.store(false, Ordering::Release);
        result
    }
}

/// Which of the sizes fits, if the block is small.
fn place(layout: Layout) -> Option<usize> {
    let size = layout.size().max(layout.align()).max(SMALLEST).next_power_of_two();
    let place = (size / SMALLEST).trailing_zeros() as usize;
    (place < SIZES).then_some(place)
}

fn size(place: usize) -> usize {
    SMALLEST << place
}

fn most(place: usize) -> usize {
    MOST_FREE / size(place)
}

/// The blocks that others gave up, or new ones.
///
/// # Safety
/// `place` must be one of the sizes.
unsafe fn restock(place: usize) -> Free {
    let spare = SPARE.with(|lists| {
        let first = lists[place];
        if !first.is_null() {
            // SAFETY: The first block of a spare list holds the next list after the next block.
            lists[place] = unsafe { first.cast::<[*mut u8; 2]>().read()[1] };
        }
        first
    });
    if !spare.is_null() {
        return Free { first: spare, count: most(place) };
    }
    let (size, count) = (size(place), SHEET / size(place));
    // SAFETY: The size is not zero. Sheets are aligned for every size, and never given back.
    let sheet = unsafe { System.alloc(Layout::from_size_align_unchecked(SHEET, 1024)) };
    if sheet.is_null() {
        return NONE;
    }
    for block in 0..count {
        // SAFETY: All blocks lie in the sheet, and have room for a place.
        unsafe {
            let next = if block + 1 < count { sheet.add((block + 1) * size) } else { null_mut() };
            sheet.add(block * size).cast::<*mut u8>().write(next);
        }
    }
    Free { first: sheet, count }
}

// SAFETY: Blocks of the lists are at least as large and as aligned as asked for, and in one list at most.
unsafe impl GlobalAlloc for Memory {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(place) = place(layout) else {
            // SAFETY: As the caller promises.
            return unsafe { System.alloc(layout) };
        };
        OWN.with(|own| {
            // SAFETY: Nothing in here allocates, so no one else on this thread has the lists.
            let free = unsafe { &mut (&mut *own.get())[place] };
            if free.first.is_null() {
                // SAFETY: The place is one of the sizes.
                *free = unsafe { restock(place) };
            }
            let block = free.first;
            if !block.is_null() {
                // SAFETY: Free blocks hold the place of the next.
                free.first = unsafe { block.cast::<*mut u8>().read() };
                free.count -= 1;
            }
            block
        })
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        let Some(place) = place(layout) else {
            // SAFETY: As the caller promises.
            return unsafe { System.dealloc(block, layout) };
        };
        OWN.with(|own| {
            // SAFETY: Nothing in here allocates, so no one else on this thread has the lists.
            let free = unsafe { &mut (&mut *own.get())[place] };
            if free.count >= most(place) {
                let full = std::mem::replace(free, NONE).first;
                SPARE.with(|lists| {
                    // SAFETY: The block is free, and has room for two places.
                    unsafe { full.cast::<*mut u8>().add(1).write(lists[place]) };
                    lists[place] = full;
                });
            }
            // SAFETY: The caller is done with the block, which has room for a place.
            unsafe { block.cast::<*mut u8>().write(free.first) };
            free.first = block;
            free.count += 1;
        });
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: The caller promises that the size is valid for the alignment.
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        match (place(layout), place(new_layout)) {
            (Some(old), Some(new)) if old == new => return block,
            // SAFETY: As the caller promises.
            (None, None) => return unsafe { System.realloc(block, layout, new_size) },
            _ => {}
        }
        // SAFETY: Both blocks are as large as what is copied, and different.
        unsafe {
            let moved = self.alloc(new_layout);
            if !moved.is_null() {
                moved.copy_from_nonoverlapping(block, layout.size().min(new_size));
                self.dealloc(block, layout);
            }
            moved
        }
    }
}
