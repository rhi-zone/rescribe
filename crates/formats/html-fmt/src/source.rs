//! Input decoding and source positions.
//!
//! html5ever's tokenizer reports no byte offsets. Tokens cover the input in
//! order, though, so a token starts where the previous one ended, and its end
//! follows either from its text or from how much of the [`BufferQueue`] the
//! tokenizer has consumed. [`Source`] keeps the decoded text of the
//! unfinished token only, plus the mapping from decoded to original offsets.

use std::collections::VecDeque;

use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::Token;

use crate::ast::Span;

const BOM: char = '\u{feff}';

pub(crate) struct Source {
    /// Decoded text from `base` up to everything fed so far.
    window: String,
    /// Decoded offset of `window[0]`.
    base: usize,
    /// Decoded offset where the last token ended.
    end: usize,
    /// `(decoded offset, original - decoded)`, ascending; an entry applies
    /// from its offset on. Never empty.
    map: VecDeque<(usize, isize)>,
    /// The last token ended in a CR, so a LF that follows belongs to it.
    after_cr: bool,
    /// Start of a UTF-8 sequence cut off by the end of the last chunk.
    partial: Vec<u8>,
    at_start: bool,
}

pub(crate) struct Located {
    pub span: Span,
    /// The token's text is byte for byte its source text.
    pub verbatim: bool,
}

impl Source {
    pub fn new() -> Self {
        Source {
            window: String::new(),
            base: 0,
            end: 0,
            map: VecDeque::from([(0, 0)]),
            after_cr: false,
            partial: Vec::new(),
            at_start: true,
        }
    }

    /// Decode a chunk as UTF-8, replacing invalid sequences with U+FFFD.
    /// Returns the text to tokenize and whether anything was replaced.
    pub fn decode(&mut self, chunk: &[u8], last: bool) -> (StrTendril, bool) {
        let joined;
        let bytes = if self.partial.is_empty() {
            chunk
        } else {
            let mut b = std::mem::take(&mut self.partial);
            b.extend_from_slice(chunk);
            joined = b;
            &joined[..]
        };
        let from = self.window.len();
        let mut replaced = false;
        let mut chunks = bytes.utf8_chunks().peekable();
        while let Some(part) = chunks.next() {
            let mut valid = part.valid();
            if self.at_start && !valid.is_empty() {
                if let Some(rest) = valid.strip_prefix(BOM) {
                    valid = rest;
                    self.shift(BOM.len_utf8() as isize);
                }
                self.at_start = false;
            }
            self.window.push_str(valid);
            let invalid = part.invalid();
            if invalid.is_empty() {
                continue;
            }
            if !last && chunks.peek().is_none() && is_incomplete(invalid) {
                self.partial = invalid.to_vec();
                break;
            }
            self.at_start = false;
            replaced = true;
            self.window.push(char::REPLACEMENT_CHARACTER);
            self.shift(invalid.len() as isize - char::REPLACEMENT_CHARACTER.len_utf8() as isize);
        }
        (StrTendril::from_slice(&self.window[from..]), replaced)
    }

    fn shift(&mut self, by: isize) {
        let at = self.fed();
        let delta = self.map.back().map_or(0, |e| e.1);
        if by != 0 {
            self.map.push_back((at, delta + by));
        }
    }

    fn fed(&self) -> usize {
        self.base + self.window.len()
    }

    fn original(&self, offset: usize) -> usize {
        let i = self.map.partition_point(|e| e.0 <= offset);
        let delta = self.map[i.saturating_sub(1)].1;
        offset.saturating_add_signed(delta)
    }

    fn rest(&self) -> &str {
        self.window.get(self.end - self.base..).unwrap_or("")
    }

    fn consumed(&self, queue: &BufferQueue) -> usize {
        self.fed().saturating_sub(queued(queue)).max(self.end)
    }

    /// Range from the end of the last token to the tokenizer's position.
    pub fn error_span(&self, queue: &BufferQueue) -> Span {
        Span::new(self.original(self.end), self.original(self.consumed(queue)))
    }

    /// The range of `token`, which the tokenizer has just produced.
    pub fn locate(&mut self, token: &Token, queue: &BufferQueue) -> Located {
        self.skip_untokenized(token);
        let start = self.end;
        let mut verbatim = false;
        self.end = match token {
            Token::CharacterTokens(text) => {
                let rest = self.rest();
                let is_reference = rest.starts_with('&') && text.len() == 1;
                if !is_reference && rest.starts_with(&**text) {
                    verbatim = true;
                    start + text.len()
                } else if &**text == "\n" && rest.starts_with('\r') {
                    self.after_cr = true;
                    start + 1
                } else if rest.starts_with('\0') {
                    start + 1
                } else {
                    // A character reference: the tokenizer gives back what it
                    // read past it, so its position is exact here.
                    self.consumed(queue)
                }
            }
            Token::NullCharacterToken if self.rest().starts_with('\0') => start + 1,
            Token::EOFToken => self.fed(),
            _ => self.consumed(queue),
        };
        let span = Span::new(self.original(start), self.original(self.end));
        if let Token::CharacterTokens(text) = token {
            verbatim &= span.end - span.start == text.len();
        }
        Located { span, verbatim }
    }

    /// At the end of the input: the range of a tag that was never finished.
    /// The tokenizer discards it.
    pub fn unfinished(&mut self) -> Option<Span> {
        self.skip_untokenized(&Token::EOFToken);
        (!self.rest().is_empty())
            .then(|| Span::new(self.original(self.end), self.original(self.fed())))
    }

    /// Advance over input that yields no token: the LF of a CRLF, CDATA
    /// section delimiters, and `</>`.
    fn skip_untokenized(&mut self, token: &Token) {
        if std::mem::take(&mut self.after_cr) && self.rest().starts_with('\n') {
            self.end += 1;
        }
        let first = match token {
            Token::CharacterTokens(text) => text.chars().next(),
            Token::CommentToken(text) if text.starts_with("[CDATA[") => Some('<'),
            _ => None,
        };
        loop {
            let rest = self.rest();
            self.end += if first != Some(']') && rest.starts_with("]]>") {
                3
            } else if first != Some('<') && rest.starts_with("</>") {
                3
            } else if first != Some('<') && rest.starts_with("<![CDATA[") {
                9
            } else {
                return;
            };
        }
    }

    /// Forget the text of finished tokens.
    pub fn compact(&mut self) {
        let done = self.end - self.base;
        if done > 0 {
            self.window.drain(..done);
            self.base = self.end;
        }
        while self.map.len() > 1 && self.map[1].0 <= self.end {
            self.map.pop_front();
        }
    }
}

/// Whether `bytes`, an invalid sequence at the end of a chunk, could still
/// become valid with more input.
fn is_incomplete(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_err_and(|e| e.error_len().is_none())
}

fn queued(queue: &BufferQueue) -> usize {
    let mut buffers = Vec::new();
    while let Some(b) = queue.pop_front() {
        buffers.push(b);
    }
    let len = buffers.iter().map(|b| b.len()).sum();
    for b in buffers.into_iter().rev() {
        queue.push_front(b);
    }
    len
}
