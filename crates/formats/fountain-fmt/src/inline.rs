//! The inline parser: one pass over a line's content with a delimiter stack.
//! Emphasis doesn't cross line breaks, so each line is parsed alone.
//!
//! Emphasis follows Markdown: a run of `*` or `_` can open emphasis unless
//! whitespace follows it, and close emphasis unless whitespace precedes it.
//! As in the original Markdown, and unlike CommonMark, this includes underscores
//! inside a word: `john_doe_smith` has `doe` underlined.

use std::borrow::Cow;
use std::ops::Range;

use crate::ast::{Inline, Span};
use crate::scan::{self, Mark, MarkKind};

/// Emphasis nested deeper than this is left as literal markers, which bounds
/// recursion over the tree.
pub(crate) const MAX_NESTING: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Style {
    Bold,
    Italic,
    Underline,
}

/// Inline content as a flat, balanced sequence.
pub(crate) enum Piece<'a> {
    Text(Cow<'a, str>, Span),
    Start(Style, Span),
    End(Style),
    Note(&'a str, Span),
    Boneyard(&'a str, Span),
}

enum Token {
    /// `from` precedes `src` by the backslash of an escape.
    Text {
        src: Range<usize>,
        from: usize,
    },
    Delimiter(usize),
    Note(Range<usize>),
    Boneyard(Range<usize>),
}

struct Delimiter {
    ch: u8,
    /// The part of the run not yet used as emphasis markers.
    rest: Range<usize>,
    run_len: usize,
    can_open: bool,
    can_close: bool,
    /// Emphasis opened by this run, innermost first.
    opens: Vec<(Style, Range<usize>)>,
    /// Emphasis closed by this run, innermost first.
    closes: Vec<Style>,
    /// Depth of the emphasis already completed after this opener.
    depth_after: usize,
}

/// Openers that later runs can match, by index into `delimiters`.
#[derive(Default)]
struct Openers {
    stack: Vec<usize>,
    /// Per kind of closer, the stack depth below which nothing matches it.
    /// This is what keeps failed searches linear overall.
    floors: [usize; 12],
}

impl Openers {
    fn truncate(&mut self, len: usize) {
        self.stack.truncate(len);
        for floor in &mut self.floors {
            *floor = (*floor).min(len);
        }
    }
}

/// Parse `range` of `buf`, part of a line with `marks`. With `trim`, whitespace
/// at its start and end is dropped. Sets `too_deep` if emphasis exceeded
/// [`MAX_NESTING`].
pub(crate) fn parse<'a>(
    buf: &'a str,
    range: Range<usize>,
    marks: &[Mark],
    trim: bool,
    too_deep: &mut bool,
) -> Vec<Piece<'a>> {
    let base = range.start;
    let text = &buf[range.clone()];
    let mut marks = marks
        .iter()
        .filter(|mark| mark.range.start >= range.start && mark.range.end <= range.end)
        .peekable();
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut delimiters: Vec<Delimiter> = Vec::new();
    let mut openers = Openers::default();
    let mut at_line_start = true;
    let mut plain = 0;
    let mut pos = 0;

    let flush = |tokens: &mut Vec<Token>, plain: usize, pos: usize| {
        if plain < pos {
            tokens.push(Token::Text {
                src: plain..pos,
                from: plain,
            });
        }
    };

    while pos < bytes.len() {
        if let Some(mark) = marks.next_if(|mark| mark.range.start == base + pos) {
            flush(&mut tokens, plain, pos);
            let end = mark.range.end - base;
            tokens.push(match mark.kind {
                MarkKind::Escape => Token::Text {
                    src: pos + 1..end,
                    from: pos,
                },
                MarkKind::Note => Token::Note(pos..end),
                MarkKind::Boneyard => Token::Boneyard(pos..end),
            });
            pos = end;
            plain = end;
            at_line_start = false;
            continue;
        }
        match bytes[pos] {
            b' ' | b'\t' => {
                let mut end = pos + 1;
                while end < bytes.len() && scan::is_ws(bytes[end]) {
                    end += 1;
                }
                let at_line_end = end == bytes.len();
                if trim && (at_line_start || at_line_end) {
                    flush(&mut tokens, plain, pos);
                    plain = end;
                }
                pos = end;
                continue;
            }
            ch @ (b'*' | b'_') => {
                let mut end = pos + 1;
                while bytes.get(end) == Some(&ch) {
                    end += 1;
                }
                let can_open = bytes.get(end).is_some_and(|&b| !scan::is_ws(b));
                let can_close = pos > 0 && !scan::is_ws(bytes[pos - 1]);
                if can_open || can_close {
                    flush(&mut tokens, plain, pos);
                    plain = end;
                    tokens.push(Token::Delimiter(delimiters.len()));
                    delimiters.push(Delimiter {
                        ch,
                        rest: pos..end,
                        run_len: end - pos,
                        can_open,
                        can_close,
                        opens: Vec::new(),
                        closes: Vec::new(),
                        depth_after: 0,
                    });
                    match_delimiter(&mut delimiters, &mut openers, too_deep);
                }
                pos = end;
            }
            _ => pos += 1,
        }
        at_line_start = false;
    }
    flush(&mut tokens, plain, pos);

    assemble(text, base, &tokens, &delimiters)
}

/// Match the last delimiter against the open ones, then keep it as an opener if
/// it can be one.
fn match_delimiter(delimiters: &mut [Delimiter], openers: &mut Openers, too_deep: &mut bool) {
    let Some((closer, before)) = delimiters.split_last_mut() else {
        return;
    };
    let index = before.len();

    while closer.can_close && !closer.rest.is_empty() {
        let kind = closer.run_len % 3
            + if closer.can_open { 3 } else { 0 }
            + if closer.ch == b'_' { 6 } else { 0 };
        let floor = openers.floors[kind];
        let found = (floor..openers.stack.len())
            .rev()
            .find(|&i| can_pair(&before[openers.stack[i]], closer));
        let Some(found) = found else {
            openers.floors[kind] = openers.stack.len();
            break;
        };
        let depth = openers.stack[found..]
            .iter()
            .map(|&i| before[i].depth_after)
            .max()
            .unwrap_or(0)
            + 1;
        if depth > MAX_NESTING {
            *too_deep = true;
            openers.truncate(0);
            break;
        }

        let opener = &mut before[openers.stack[found]];
        let (style, len) = if closer.ch == b'_' {
            (Style::Underline, 1)
        } else if opener.rest.len() >= 2 && closer.rest.len() >= 2 {
            (Style::Bold, 2)
        } else {
            (Style::Italic, 1)
        };
        opener.rest.end -= len;
        closer.rest.start += len;
        opener
            .opens
            .push((style, opener.rest.end..closer.rest.start));
        closer.closes.push(style);
        opener.depth_after = depth;

        let exhausted = opener.rest.is_empty();
        openers.truncate(if exhausted { found } else { found + 1 });
        if exhausted && let Some(&outer) = openers.stack.last() {
            before[outer].depth_after = before[outer].depth_after.max(depth);
        }
    }

    if closer.can_open && !closer.rest.is_empty() {
        openers.stack.push(index);
    }
}

fn can_pair(opener: &Delimiter, closer: &Delimiter) -> bool {
    if opener.ch != closer.ch {
        return false;
    }
    // CommonMark's rule for runs that could both open and close: it makes
    // `**a*b**` bold rather than an italic `a` between stray asterisks.
    let ambiguous = closer.ch == b'*'
        && (opener.can_close || closer.can_open)
        && (opener.run_len + closer.run_len).is_multiple_of(3);
    !ambiguous || closer.run_len.is_multiple_of(3)
}

/// Collects pieces, merging adjacent text.
struct Assembler<'a> {
    text: &'a str,
    base: usize,
    pieces: Vec<Piece<'a>>,
    pending: Option<PendingText>,
}

struct PendingText {
    src: Range<usize>,
    from: usize,
    /// Set once the text is no longer a contiguous slice of the source.
    owned: Option<String>,
}

impl<'a> Assembler<'a> {
    fn span(&self, range: &Range<usize>) -> Span {
        Span::new(self.base + range.start, self.base + range.end)
    }

    fn text(&mut self, src: Range<usize>, from: usize) {
        if src.is_empty() {
            return;
        }
        match &mut self.pending {
            None => {
                self.pending = Some(PendingText {
                    src,
                    from,
                    owned: None,
                });
            }
            Some(pending) => {
                if pending.owned.is_some() || pending.src.end != src.start {
                    let first = &self.text[pending.src.clone()];
                    pending
                        .owned
                        .get_or_insert_with(|| first.to_string())
                        .push_str(&self.text[src.clone()]);
                }
                pending.src.end = src.end;
            }
        }
    }

    fn piece(&mut self, piece: Piece<'a>) {
        self.flush();
        self.pieces.push(piece);
    }

    fn flush(&mut self) {
        if let Some(pending) = self.pending.take() {
            let span = self.span(&(pending.from..pending.src.end));
            let text = match pending.owned {
                Some(owned) => Cow::Owned(owned),
                None => Cow::Borrowed(&self.text[pending.src]),
            };
            self.pieces.push(Piece::Text(text, span));
        }
    }
}

fn assemble<'a>(
    text: &'a str,
    base: usize,
    tokens: &[Token],
    delimiters: &[Delimiter],
) -> Vec<Piece<'a>> {
    let mut out = Assembler {
        text,
        base,
        pieces: Vec::with_capacity(tokens.len()),
        pending: None,
    };
    for token in tokens {
        match token {
            Token::Text { src, from } => out.text(src.clone(), *from),
            Token::Delimiter(index) => {
                let delimiter = &delimiters[*index];
                for style in &delimiter.closes {
                    out.piece(Piece::End(*style));
                }
                out.text(delimiter.rest.clone(), delimiter.rest.start);
                for (style, range) in delimiter.opens.iter().rev() {
                    let span = out.span(range);
                    out.piece(Piece::Start(*style, span));
                }
            }
            Token::Note(range) => {
                let span = out.span(range);
                out.piece(Piece::Note(&text[range.start + 2..range.end - 2], span));
            }
            Token::Boneyard(range) => {
                let span = out.span(range);
                out.piece(Piece::Boneyard(&text[range.start + 2..range.end - 2], span));
            }
        }
    }
    out.flush();
    out.pieces
}

/// Append the tree of a balanced sequence of pieces to `content`.
pub(crate) fn build_tree(pieces: Vec<Piece<'_>>, content: &mut Vec<Inline>) {
    let mut outer: Vec<(Vec<Inline>, Span)> = Vec::new();
    for piece in pieces {
        match piece {
            Piece::Text(text, span) => content.push(Inline::Text {
                text: text.into_owned(),
                span,
            }),
            Piece::Note(text, span) => content.push(Inline::Note {
                text: text.to_string(),
                span,
            }),
            Piece::Boneyard(text, span) => content.push(Inline::Boneyard {
                text: text.to_string(),
                span,
            }),
            Piece::Start(_, span) => outer.push((std::mem::take(content), span)),
            Piece::End(style) => {
                let Some((parent, span)) = outer.pop() else {
                    continue;
                };
                let inner = std::mem::replace(content, parent);
                content.push(match style {
                    Style::Bold => Inline::Bold {
                        content: inner,
                        span,
                    },
                    Style::Italic => Inline::Italic {
                        content: inner,
                        span,
                    },
                    Style::Underline => Inline::Underline {
                        content: inner,
                        span,
                    },
                });
            }
        }
    }
}
