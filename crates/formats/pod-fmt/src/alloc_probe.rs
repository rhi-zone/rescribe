//! Allocator that tracks live bytes, for the memory tests.
//!
//! A test binary can have only one `#[global_allocator]`, so the tests share
//! this one. Counts are per thread because tests run concurrently.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct TrackingAlloc;

thread_local! {
    /// Current live bytes on this thread.
    pub(crate) static CURRENT_BYTES: Cell<usize> = const { Cell::new(0) };
    /// Bytes ever allocated on this thread.
    pub(crate) static TOTAL_BYTES: Cell<usize> = const { Cell::new(0) };
    /// Peak live bytes on this thread since the last reset.
    pub(crate) static PEAK_BYTES: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for TrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        TOTAL_BYTES.with(|t| t.set(t.get() + layout.size()));
        let current = CURRENT_BYTES.with(|c| {
            c.set(c.get() + layout.size());
            c.get()
        });
        PEAK_BYTES.with(|p| p.set(p.get().max(current)));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        CURRENT_BYTES.with(|c| c.set(c.get().saturating_sub(layout.size())));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: TrackingAlloc = TrackingAlloc;
