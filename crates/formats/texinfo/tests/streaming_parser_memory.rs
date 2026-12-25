//! `StreamingParser` holds a line and the open constructs, so its peak live heap must not grow
//! with the document, nor with a block of raw content.
//!
//! The counters are per thread, so that other tests in this process do not disturb them.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use texinfo::StreamingParser;

// ---------------------------------------------------------------------------
// Peak-live-bytes allocator
// ---------------------------------------------------------------------------

thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

/// Does nothing while the thread's storage is gone, as when the thread ends.
fn count(added: usize, removed: usize) {
    let _ = LIVE.try_with(|live| {
        let peak = live.get() + added as isize;
        live.set(peak - removed as isize);
        let _ = PEAK.try_with(|p| p.set(p.get().max(peak)));
    });
}

struct PeakAlloc;

unsafe impl GlobalAlloc for PeakAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size(), 0);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(0, layout.size());
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(new_size, layout.size());
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: PeakAlloc = PeakAlloc;

/// Build a synthetic multi-section Texinfo document with `sections`
/// sections, each a heading followed by a paragraph and a small itemized
/// list, so the document exercises headings, paragraphs, and an
/// `@end`-delimited environment per section.
fn synthetic_doc(sections: usize) -> Vec<u8> {
    let mut s = String::with_capacity(sections * 200);
    s.push_str("@settitle Synthetic Benchmark Document\n\n");
    for i in 0..sections {
        s.push_str(&format!("@chapter Section {i}\n\n"));
        s.push_str(&format!(
            "This is paragraph number {i} with enough text to be worth measuring, \
             covering the section's introductory material in reasonable detail.\n\n"
        ));
        s.push_str("@itemize\n@item First point\n@item Second point\n@end itemize\n\n");
    }
    s.into_bytes()
}

/// Feed `input` through `StreamingParser` in small (61-byte) chunks — large
/// enough to be realistic, small enough to exercise cross-chunk boundary
/// handling — and return the peak live heap observed above `before`, in
/// bytes.
fn peak_bytes_for(input: &[u8]) -> u64 {
    let before = LIVE.get();
    PEAK.set(before);

    let mut count = 0usize;
    let mut parser = StreamingParser::new(|_e| count += 1);
    for chunk in input.chunks(61) {
        parser.feed(chunk);
    }
    parser.finish();
    std::hint::black_box(count);

    PEAK.get().saturating_sub(before).max(0) as u64
}

#[test]
fn streaming_parser_peak_memory_is_flat_in_document_size() {
    // Warm up so lazily-initialised globals do not land inside a
    // measurement.
    let _ = peak_bytes_for(&synthetic_doc(5));

    let small_doc = synthetic_doc(50);
    let large_doc = synthetic_doc(500); // 10x the sections

    let small = peak_bytes_for(&small_doc).max(1);
    let large = peak_bytes_for(&large_doc);

    let ratio = large as f64 / small as f64;
    println!(
        "peak live heap: 50 sections ({} B input) = {small} B, 500 sections ({} B input) = \
         {large} B (ratio {ratio:.2}x)",
        small_doc.len(),
        large_doc.len(),
    );
    assert!(
        ratio < 3.0,
        "peak live heap grew {ratio:.2}x for a 10x longer document ({small} -> {large} bytes, \
         input {} -> {} bytes). StreamingParser must not buffer the whole input; peak memory \
         must track the largest unit and nesting depth, not document length.",
        small_doc.len(),
        large_doc.len(),
    );
}

#[test]
fn streaming_parser_peak_memory_is_flat_in_raw_block_size() {
    let block = |lines: usize| {
        let content = "<p>A line of raw content.</p>\n".repeat(lines);
        format!("@html\n{content}@end html\n").into_bytes()
    };
    let _ = peak_bytes_for(&block(5));
    let small = peak_bytes_for(&block(100)).max(1);
    let large = peak_bytes_for(&block(10_000));
    assert!(large < 3 * small, "peak live heap {small} -> {large} bytes");
}
