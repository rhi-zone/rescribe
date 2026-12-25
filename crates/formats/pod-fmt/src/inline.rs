//! Formatting codes: the tokenizer and the inline parser.

use std::borrow::Cow;

use crate::ast::{FormatCode, Span};
use crate::charset::Charset;
use crate::entities::resolve_entity;
use crate::link::link_extent;
use crate::parse::{Sink, warning};

pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Reduce each run of whitespace to one space.
pub(crate) fn collapse(s: Cow<'_, str>) -> Cow<'_, str> {
    let b = s.as_bytes();
    let is_plain = |(i, &c): (usize, &u8)| {
        !is_space(c) || (c == b' ' && b.get(i + 1).is_none_or(|&n| !is_space(n)))
    };
    if b.iter().enumerate().all(is_plain) {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        let space = matches!(c, ' ' | '\t' | '\n' | '\r');
        if !space {
            out.push(c);
        } else if !in_space {
            out.push(' ');
        }
        in_space = space;
    }
    Cow::Owned(out)
}

pub(crate) enum Token {
    /// `X<` or `X<<` plus the whitespace that must follow the latter.
    Open {
        letter: u8,
        brackets: usize,
        next: usize,
    },
    /// The brackets that close the innermost code.
    Close {
        next: usize,
    },
    Text {
        next: usize,
    },
}

/// Read the token at `i`. `closer` is the number of brackets that close the
/// innermost open code, or 0 outside any code.
///
/// Text tokens stop only where a code might open or close, so scanning a
/// paragraph takes linear time.
pub(crate) fn token(b: &[u8], i: usize, closer: usize) -> Token {
    let c = b[i];
    if c.is_ascii_uppercase() && b.get(i + 1) == Some(&b'<') {
        let after = i + 1 + run(b, i + 1, |c| c == b'<');
        let brackets = after - i - 1;
        let spaces = run(b, after, is_space);
        return if brackets > 1 && spaces > 0 {
            Token::Open {
                letter: c,
                brackets,
                next: after + spaces,
            }
        } else {
            Token::Open {
                letter: c,
                brackets: 1,
                next: i + 2,
            }
        };
    }
    if c == b'>' {
        if closer == 1 {
            return Token::Close { next: i + 1 };
        }
        let len = run(b, i, |c| c == b'>');
        return if closer > 1 && len >= closer && closes(b, i) {
            Token::Close { next: i + closer }
        } else {
            Token::Text { next: i + len }
        };
    }
    let mut next = i + 1;
    while next < b.len() && b[next] != b'>' {
        if b[next] == b'<' && b[next - 1].is_ascii_uppercase() {
            return Token::Text { next: next - 1 };
        }
        next += 1;
    }
    Token::Text { next }
}

/// Whether whitespace precedes the brackets at `i`, other than a single space
/// that the opening brackets need: Pod::Simple doesn't close `C<< >>`.
fn closes(b: &[u8], i: usize) -> bool {
    if i == 0 || !is_space(b[i - 1]) {
        return false;
    }
    let opening = b[..i - 1].iter().rev().take_while(|&&c| c == b'<').count();
    opening < 2 || i < opening + 2 || !b[i - opening - 2].is_ascii_uppercase()
}

fn run(b: &[u8], start: usize, pred: impl Fn(u8) -> bool) -> usize {
    b[start..].iter().take_while(|&&c| pred(c)).count()
}

/// The text of one paragraph and its place in the input.
#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
    pub bytes: &'a [u8],
    /// Input offset of `bytes[0]`.
    pub base: usize,
    pub charset: Charset,
}

impl<'a> Source<'a> {
    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.base + start, self.base + end)
    }

    fn text(&self, start: usize, end: usize) -> Cow<'a, str> {
        collapse(self.charset.decode(&self.bytes[start..end]))
    }
}

struct OpenCode {
    /// `None` for a link's text.
    code: Option<FormatCode>,
    brackets: usize,
    start: usize,
}

/// Parse formatting codes, sending balanced events to `sink`. In a link's
/// target (`in_link`), `L<...>` isn't a link.
pub(crate) fn parse_inlines<'a, S: Sink<'a>>(src: Source<'a>, in_link: bool, sink: &mut S) {
    let b = src.bytes;
    let mut stack: Vec<OpenCode> = Vec::new();
    // While inside a link's text: where the `|` ends it, and where the link ends.
    let mut link: Option<(usize, usize)> = None;
    let mut text_start = 0;
    let mut i = 0;

    let flush = |sink: &mut S, start: usize, end: usize| {
        if start < end {
            sink.text(src.text(start, end), src.span(start, end));
        }
    };

    loop {
        if let Some((pipe, end)) = link
            && i >= pipe
        {
            flush(sink, text_start, pipe);
            stack.pop();
            sink.end_link(src.base + end);
            link = None;
            i = end;
            text_start = i;
            continue;
        }
        if i >= b.len() {
            break;
        }
        match token(b, i, stack.last().map_or(0, |open| open.brackets)) {
            Token::Text { next } => {
                i = match (link, stack.last()) {
                    (Some((pipe, _)), Some(OpenCode { code: None, .. })) => next.min(pipe),
                    _ => next,
                };
            }
            Token::Close { next } => {
                let Some(open) = stack.pop() else {
                    i = next;
                    continue;
                };
                let mut text_end = i;
                if open.brackets > 1 {
                    while text_end > text_start && is_space(b[text_end - 1]) {
                        text_end -= 1;
                    }
                }
                flush(sink, text_start, text_end);
                if let Some(code) = open.code {
                    sink.end_format(code, src.base + next);
                }
                i = next;
                text_start = i;
            }
            Token::Open {
                letter,
                brackets,
                next,
            } => {
                flush(sink, text_start, i);
                let start = i;
                i = next;
                if letter == b'E'
                    && let Some((name_end, end)) = entity(b, next, brackets)
                {
                    let name = src.text(next, name_end);
                    let span = src.span(start, end);
                    if end == name_end {
                        sink.diagnostic(unterminated('E', span));
                    }
                    if resolve_entity(&name).is_none() {
                        sink.diagnostic(warning(
                            span,
                            "pod::unknown-entity",
                            format!("unknown escape E<{name}>"),
                        ));
                    }
                    sink.entity(name, span);
                    i = end;
                    text_start = i;
                    continue;
                }
                if letter == b'L' && !in_link && link.is_none() {
                    let extent = link_extent(b, next, brackets);
                    if next < extent.content_end {
                        let target_start = extent.pipe.map_or(next, |pipe| pipe + 1);
                        let mut target = src.text(target_start, extent.content_end);
                        if !extent.unclosed.is_empty() {
                            target.to_mut().push_str(&extent.unclosed);
                        }
                        sink.start_link(target, extent.pipe.is_some(), brackets, src.base + start);
                        if extent.end == extent.content_end {
                            sink.diagnostic(unterminated('L', src.span(start, extent.end)));
                        }
                        if let Some(pipe) = extent.pipe {
                            link = Some((pipe, extent.end));
                            stack.push(OpenCode {
                                code: None,
                                brackets,
                                start,
                            });
                        } else {
                            sink.end_link(src.base + extent.end);
                            i = extent.end;
                        }
                        text_start = i;
                        continue;
                    }
                }
                let code = FormatCode::from_letter(char::from(letter));
                if let FormatCode::Unknown(letter) = code {
                    sink.diagnostic(warning(
                        src.span(start, next),
                        "pod::unknown-code",
                        match letter {
                            'E' => "malformed E<> escape".to_string(),
                            'L' => "empty or nested L<> link".to_string(),
                            _ => format!("unknown formatting code {letter}<>"),
                        },
                    ));
                }
                sink.start_format(code, brackets, src.base + start);
                stack.push(OpenCode {
                    code: Some(code),
                    brackets,
                    start,
                });
                text_start = i;
            }
        }
    }

    flush(sink, text_start, b.len());
    while let Some(open) = stack.pop() {
        if let Some(code) = open.code {
            let span = src.span(open.start, b.len());
            sink.diagnostic(unterminated(code.letter(), span));
            sink.end_format(code, span.end);
        }
    }
}

fn unterminated(letter: char, span: Span) -> crate::ast::Diagnostic {
    warning(
        span,
        "pod::unterminated-code",
        format!("{letter}<> isn't closed by the end of its paragraph"),
    )
}

/// The end of the name and of the code, if the `E` code whose content starts
/// at `start` holds a single word, as perlpodspec requires. An
/// unterminated one ends with the paragraph.
fn entity(b: &[u8], start: usize, brackets: usize) -> Option<(usize, usize)> {
    let name_end = start + run(b, start, |c| c.is_ascii_alphanumeric() || c == b'_');
    let spaces = if brackets > 1 {
        run(b, name_end, is_space)
    } else {
        0
    };
    let close = name_end + spaces;
    if name_end > start && name_end == b.len() {
        return Some((name_end, name_end));
    }
    let closed = run(b, close, |c| c == b'>') >= brackets && (brackets == 1 || spaces > 0);
    (name_end > start && closed).then_some((name_end, close + brackets))
}
