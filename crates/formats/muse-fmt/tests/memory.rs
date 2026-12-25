//! Peak memory of the streaming APIs on input much larger than any construct
//! in it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use muse_fmt::{Events as _, MuseDoc, StreamingParser, Writer};

thread_local! {
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

struct Counting;

fn count(bytes: isize) {
    // Fails only while the thread is shutting down.
    let _ = CURRENT.try_with(|current| {
        current.set(current.get() + bytes);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(current.get())));
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// The most bytes allocated at once by `f`, beyond what was before.
fn peak(f: impl FnOnce()) -> isize {
    let before = CURRENT.get();
    PEAK.set(before);
    f();
    PEAK.get() - before
}

const SECTION: &str = "* Heading\n#anchor\n\nSome *text* with [[a][a link]].\n\n - item\n\n   \
                       more\n   1. nested\n\n<quote>\n| a | b |\n</quote>\n\n\
                       <example>\ncode\n</example>\n\n";

fn input() -> String {
    SECTION.repeat(5000)
}

const LIMIT: isize = 32 * 1024;

#[test]
fn events_are_lazy() {
    let input = input();
    let used = peak(|| {
        assert!(MuseDoc::events(input.as_bytes()).take(10).count() == 10);
    });
    assert!(used < LIMIT, "{used} bytes for the first events");
    let used = peak(|| assert!(MuseDoc::events(input.as_bytes()).count() > 100_000));
    assert!(used < LIMIT, "{used} bytes for all events");
}

#[test]
fn streaming_parser_keeps_only_the_open_construct() {
    let input = input();
    let used = peak(|| {
        let mut events = 0;
        let mut parser = StreamingParser::new(|_| events += 1);
        for chunk in input.as_bytes().chunks(100) {
            parser.feed(chunk);
        }
        parser.finish();
        assert!(events > 100_000);
    });
    assert!(used < LIMIT, "{used} bytes");
}

#[test]
fn writer_keeps_only_the_open_block() {
    let input = input();
    let used = peak(|| {
        let mut w = Writer::new(std::io::sink());
        for event in MuseDoc::events(input.as_bytes()) {
            w.write_event(event);
        }
        w.finish();
    });
    assert!(used < LIMIT, "{used} bytes");
}
