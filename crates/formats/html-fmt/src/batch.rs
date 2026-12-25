//! Chunk-driven HTML parsers.
//!
//! [`StreamingParser`] calls a handler for each event as soon as the input
//! fed so far determines it. [`BatchParser`] builds the tree as input
//! arrives and returns it at the end.
//!
//! # Example — AST style
//! ```no_run
//! use html_fmt::batch::BatchParser;
//!
//! let mut p = BatchParser::new();
//! p.feed(b"<h1>Hello</h1>");
//! p.feed(b"<p>World</p>");
//! let (doc, diags) = p.finish();
//! ```
//!
//! # Example — event callback style
//! ```no_run
//! use html_fmt::batch::StreamingParser;
//! use html_fmt::OwnedEvent;
//!
//! let mut events = Vec::new();
//! let mut p = StreamingParser::new(|ev: OwnedEvent| events.push(ev));
//! p.feed(b"<h1>Hello</h1>");
//! p.feed(b"<p>World</p>");
//! p.finish();
//! ```

use crate::ast::{Diagnostic, HtmlDoc};
use crate::events::{EventBackend, OwnedEvent};
use crate::sink::Driver;
use crate::tree::Tree;

pub use rescribe_format_api::Handler;

/// Chunk-driven HTML parser that returns the full AST on finish.
pub struct BatchParser {
    driver: Driver<Tree>,
}

impl Default for BatchParser {
    fn default() -> Self {
        Self::new()
    }
}

impl BatchParser {
    pub fn new() -> Self {
        BatchParser {
            driver: Driver::new(Tree::default()),
        }
    }

    /// Feed a chunk of input bytes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.driver.feed(chunk);
    }

    /// Finish parsing and return the AST.
    pub fn finish(self) -> (HtmlDoc, Vec<Diagnostic>) {
        crate::parse::finish(self.driver)
    }
}

/// Chunked streaming HTML parser that delivers events to a [`Handler`].
///
/// Memory is bounded by the largest token plus the open elements and active
/// formatting elements, not by the document; see [`crate::events`]. Text may
/// be split differently between `Text` and `TextAppended` events depending on
/// chunk boundaries; everything else is independent of them.
pub struct StreamingParser<H: Handler<OwnedEvent>> {
    driver: Driver<EventBackend<'static, H>>,
}

impl<H: Handler<OwnedEvent>> StreamingParser<H> {
    pub fn new(handler: H) -> Self {
        StreamingParser {
            driver: Driver::new(EventBackend::new(None, handler)),
        }
    }

    /// Call `callback` for each diagnostic.
    pub fn on_diagnostic(self, callback: impl FnMut(Diagnostic) + 'static) -> Self {
        self.driver.backend().on_diagnostic = Some(Box::new(callback));
        self
    }

    /// Parse a chunk, calling the handler for every event it completes.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.driver.feed(chunk);
    }

    /// Signal the end of the input, which ends all open elements.
    pub fn finish(self) {
        self.driver.finish();
    }
}
