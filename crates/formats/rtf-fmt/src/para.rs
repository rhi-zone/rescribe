//! The paragraph being read: a stack of open inline nodes.

use crate::ast::{Inline, Span};
use crate::format::{Format, plan};
use crate::words::raw_is_formatted;

/// Wrappers ending at the same place take their ends from the closing braces
/// there; this many of them are remembered. There are fewer kinds of wrapper.
const MAX_CLOSES: usize = 16;

enum Kind {
    Format(Format),
    Field { url: Option<String>, field: String },
}

struct Frame {
    kind: Kind,
    children: Vec<Inline>,
    start: usize,
}

#[derive(Default)]
pub(crate) struct Para {
    frames: Vec<Frame>,
    root: Vec<Inline>,
    /// Offset of the paragraph's first token.
    pub(crate) start: Option<usize>,
    /// Offset of the first token since the last content or closing brace: where
    /// a wrapper opened now begins in the source.
    pub(crate) change: Option<usize>,
    /// Ends of the closing braces since the last content.
    closes: Vec<usize>,
    /// End of the last content.
    end: usize,
    /// `{\listtext …}` or `{\pntext …}`: the numbering as rendered by the
    /// application that wrote the file.
    pub(crate) marker_text: String,
}

impl Para {
    /// Whether the paragraph has anything a reader would see.
    pub(crate) fn has_visible(&self) -> bool {
        !self.marker_text.is_empty()
            || !self.frames.is_empty()
            || self.root.iter().any(|i| match i {
                Inline::Raw { rtf, .. } => raw_is_formatted(rtf),
                _ => true,
            })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.marker_text.is_empty() && self.frames.is_empty() && self.root.is_empty()
    }

    pub(crate) fn end(&self) -> usize {
        self.closes.last().map_or(self.end, |c| self.end.max(*c))
    }

    fn top(&mut self) -> &mut Vec<Inline> {
        match self.frames.last_mut() {
            Some(frame) => &mut frame.children,
            None => &mut self.root,
        }
    }

    /// Notes that content was read at `start..end`.
    fn content(&mut self, start: usize, end: usize) {
        self.start.get_or_insert(start);
        self.end = end;
        self.change = None;
        self.closes.clear();
    }

    pub(crate) fn brace_closed(&mut self, end: usize) {
        self.change = None;
        if self.closes.len() == MAX_CLOSES {
            self.closes.pop();
        }
        self.closes.push(end);
    }

    /// Closes the innermost `count` frames.
    fn pop(&mut self, count: usize) {
        for k in 0..count {
            let Some(frame) = self.frames.pop() else {
                return;
            };
            let close = match self.closes.len() {
                0 => self.end,
                n => self.closes[k.min(n - 1)],
            };
            let span = Span::new(frame.start, close.max(self.end));
            let node = match frame.kind {
                Kind::Format(format) => format.wrap(frame.children, span),
                Kind::Field {
                    url: Some(url),
                    field,
                } => Inline::Link {
                    url,
                    field,
                    children: frame.children,
                    span,
                },
                Kind::Field { url: None, field } => Inline::Field {
                    field,
                    children: frame.children,
                    span,
                },
            };
            self.top().push(node);
        }
    }

    /// Number of frames up to and including the innermost field.
    fn base(&self) -> usize {
        self.frames
            .iter()
            .rposition(|f| matches!(f.kind, Kind::Field { .. }))
            .map_or(0, |i| i + 1)
    }

    /// Ends the formatting in force, for content outside of all of it.
    pub(crate) fn close_formats(&mut self) {
        self.pop(self.frames.len() - self.base());
    }

    /// Makes the formatting in `target` the one in force for content at `at`.
    pub(crate) fn sync(&mut self, target: &[Format], at: usize) {
        let base = self.base();
        let open: Vec<Format> = self.frames[base..]
            .iter()
            .filter_map(|f| match &f.kind {
                Kind::Format(format) => Some(format.clone()),
                Kind::Field { .. } => None,
            })
            .collect();
        let (keep, add) = plan(&open, target);
        self.pop(open.len() - keep);
        let start = self.change.unwrap_or(at);
        for format in add {
            self.frames.push(Frame {
                kind: Kind::Format(format),
                children: Vec::new(),
                start,
            });
        }
    }

    pub(crate) fn text(&mut self, text: &str, start: usize, end: usize) {
        self.content(start, end);
        let top = self.top();
        if let Some(Inline::Text { text: last, span }) = top.last_mut() {
            last.push_str(text);
            span.end = end;
        } else {
            top.push(Inline::Text {
                text: text.to_string(),
                span: Span::new(start, end),
            });
        }
    }

    /// Counts source up to `end` as part of the last content.
    pub(crate) fn extend(&mut self, end: usize) {
        if let Some(Inline::Text { span, .. } | Inline::Raw { span, .. }) = self.top().last_mut() {
            span.end = end;
            self.end = end;
            self.change = None;
        }
    }

    pub(crate) fn push(&mut self, inline: Inline) {
        let span = inline.span();
        self.content(span.start, span.end);
        self.top().push(inline);
    }

    pub(crate) fn push_first(&mut self, inline: Inline) {
        self.pop(self.frames.len());
        self.root.insert(0, inline);
    }

    /// Opens a field at `start`, whose source has been read up to `end`.
    pub(crate) fn open_field(
        &mut self,
        url: Option<String>,
        field: String,
        start: usize,
        end: usize,
    ) {
        self.close_formats();
        self.content(start, end);
        self.frames.push(Frame {
            kind: Kind::Field { url, field },
            children: Vec::new(),
            start,
        });
    }

    /// Closes the innermost field, which ends at `end`.
    pub(crate) fn close_field(&mut self, end: usize) {
        self.close_formats();
        self.closes.clear();
        self.end = end;
        self.pop(1);
    }

    /// Closes everything and returns the paragraph's content.
    pub(crate) fn finish(&mut self) -> Vec<Inline> {
        self.pop(self.frames.len());
        std::mem::take(&mut self.root)
    }
}
