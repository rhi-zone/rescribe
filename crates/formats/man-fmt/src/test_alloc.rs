//! Counts what a test allocates. All counters belong to the thread, since tests
//! run in parallel.

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

fn count(change: impl FnOnce(usize) -> usize) {
    // It fails while the thread is being destroyed.
    let _ = CURRENT.try_with(|current| {
        current.set(change(current.get()));
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(current.get())));
    });
}

// SAFETY: every call is passed on to `System` unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(|n| n + layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // Memory from another thread may be freed here.
        count(|n| n.saturating_sub(layout.size()));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Run `f` and return the most memory it held at one time, in bytes.
pub fn peak(f: impl FnOnce()) -> usize {
    let before = CURRENT.get();
    PEAK.set(before);
    f();
    PEAK.get() - before
}
