//! Peak live heap of `tikiwiki::writer::Writer` must stay flat as the document
//! grows: it writes each block to the sink when the block ends.
//!
//! The counters are thread-local, so other threads don't disturb them.

use std::alloc::{GlobalAlloc, Layout, System};
use std::borrow::Cow;
use std::cell::Cell;
use std::io::Write;

use tikiwiki::OwnedEvent;
use tikiwiki::writer::Writer;

// ---------------------------------------------------------------------------
// Peak-live-bytes allocator
// ---------------------------------------------------------------------------

thread_local! {
    /// Can go below zero: memory may be freed by another thread than the one
    /// that allocated it.
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn count(change: isize) {
    // Fails while the thread is being torn down, which is after the test.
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
        count(new_size as isize);
        count(-(layout.size() as isize));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: PeakAlloc = PeakAlloc;

/// A sink that discards bytes rather than accumulating them, so the emitted
/// output itself (which necessarily grows with the document — that's
/// inherent to producing it, not a property of the writer) never enters the
/// measurement. Mirrors what a real streaming consumer (a socket, a file, a
/// downstream transform) would do.
struct NullSink {
    total: u64,
}

impl Write for NullSink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.total += data.len() as u64;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Feed `paragraphs` paragraphs through the writer and return the peak live
/// heap observed during the run, in bytes.
///
/// Each paragraph's text is a freshly formatted owned `String`, constructed
/// inside the loop: the writer must not retain it past the event that
/// carries it. Nothing is pre-built into a `Vec`, so any growth measured
/// here belongs to the writer itself.
fn peak_bytes_for(paragraphs: usize) -> u64 {
    let before = LIVE.get();
    PEAK.set(before);

    let mut w = Writer::new(NullSink { total: 0 });
    for i in 0..paragraphs {
        w.write_event(OwnedEvent::StartParagraph);
        w.write_event(OwnedEvent::Text(Cow::Owned(format!(
            "paragraph {i} with enough text to be worth measuring"
        ))));
        w.write_event(OwnedEvent::EndParagraph);
    }
    w.finish();

    (PEAK.get() - before) as u64
}

#[test]
fn writer_peak_memory_is_flat_in_document_size() {
    // Warm up so lazily-initialised globals do not land inside a
    // measurement.
    let _ = peak_bytes_for(10);

    let small = peak_bytes_for(1_000).max(1);
    let large = peak_bytes_for(100_000);

    let ratio = large as f64 / small as f64;
    println!(
        "peak live heap: 1k paragraphs = {small} B, 100k paragraphs = {large} B (ratio {ratio:.2}x)"
    );
    assert!(
        ratio < 2.0,
        "peak live heap grew {ratio:.2}x for a 100x longer document \
         ({small} -> {large} bytes). The streaming writer must not accumulate \
         events or reconstruct an AST; peak memory must track nesting depth, \
         not document length."
    );
}
