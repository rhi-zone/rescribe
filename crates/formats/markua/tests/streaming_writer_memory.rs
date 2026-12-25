//! The writer must not hold more memory for a longer document.

use std::alloc::{GlobalAlloc, Layout, System};
use std::borrow::Cow;
use std::cell::Cell;

use markua::OwnedMarkuaEvent;
use markua::writer::Writer;

thread_local! {
    /// Bytes allocated by this thread and not freed by it. Negative if it frees
    /// what another thread allocated.
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn count(change: isize) {
    // Fails while the thread is torn down, when nothing is measured.
    let _ = LIVE.try_with(|live| {
        live.set(live.get() + change);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(live.get())));
    });
}

struct PeakAlloc;

unsafe impl GlobalAlloc for PeakAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // Both blocks can exist while the content moves.
        count(new_size as isize);
        count(-(layout.size() as isize));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: PeakAlloc = PeakAlloc;

/// The peak of live bytes while writing this many paragraphs. The events are
/// made one by one, so that they do not count.
fn peak_bytes_for(paragraphs: usize) -> isize {
    let before = LIVE.get();
    PEAK.set(before);

    let mut w = Writer::new(std::io::sink());
    for i in 0..paragraphs {
        w.write_event(OwnedMarkuaEvent::StartParagraph);
        w.write_event(OwnedMarkuaEvent::Text(Cow::Owned(format!(
            "paragraph {i} with enough text to be worth measuring"
        ))));
        w.write_event(OwnedMarkuaEvent::EndParagraph);
    }
    w.finish();

    PEAK.get() - before
}

#[test]
fn writer_peak_memory_is_flat_in_document_size() {
    // Keeps lazily initialized globals out of the measurement.
    let _ = peak_bytes_for(10);

    let small = peak_bytes_for(1_000).max(1);
    let large = peak_bytes_for(100_000);
    assert!(
        large < 2 * small,
        "peak live heap grew from {small} to {large} bytes for a 100 times longer document"
    );
}
