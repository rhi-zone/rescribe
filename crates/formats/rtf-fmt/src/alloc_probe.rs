//! Test-only allocator-tracking infrastructure, shared by every module's
//! memory-shape tests in this crate.
//!
//! Only one `#[global_allocator]` is allowed per test binary, and `cargo
//! test`'s `--lib` harness links every module's `#[cfg(test)] mod tests`
//! into that single binary — so any module needing a memory-shape test must
//! share one definition rather than each declaring their own.
//!
//! The counters are per thread because `cargo test` runs the binary's tests on
//! several threads: what other tests allocate at the same time must not count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

pub(crate) struct TrackingAlloc;

thread_local! {
    /// Current live bytes on this thread.
    pub(crate) static CURRENT_BYTES: Cell<usize> = const { Cell::new(0) };
    /// Peak live bytes on this thread since the last reset.
    pub(crate) static PEAK_BYTES: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for TrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let cur = CURRENT_BYTES.with(|c| {
            let v = c.get() + layout.size();
            c.set(v);
            v
        });
        PEAK_BYTES.with(|p| {
            if cur > p.get() {
                p.set(cur);
            }
        });
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        CURRENT_BYTES.with(|c| c.set(c.get().saturating_sub(layout.size())));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: TrackingAlloc = TrackingAlloc;
