//! TeX's tokenizer ("the eyes and mouth", TeXbook chapter 7) under LaTeX's
//! default category codes.
//!
//! The lexer knows no command names. It works on a window of the source and
//! reports [`Incomplete`] when the window ends before the token provably
//! does, so the same code serves in-memory and chunked input.
//!
//! | catcode | characters | token |
//! |---|---|---|
//! | 0 | `\` | [`Tok::ControlSequence`] |
//! | 1, 2 | `{` `}` | [`Tok::GroupOpen`], [`Tok::GroupClose`] |
//! | 3 | `$` | [`Tok::MathInline`], [`Tok::MathDisplay`] (whole span) |
//! | 4 | `&` | [`Tok::AlignTab`] |
//! | 5, 10 | line end, blank | part of [`Tok::Text`], [`Tok::Ignored`], or [`Tok::ParBreak`] |
//! | 6 | `#` | [`Tok::Parameter`] |
//! | 13 | `~` | [`Tok::Tie`] |
//! | 14 | `%` | [`Tok::Comment`] |
//! | 7, 8, 11, 12 | everything else | [`Tok::Text`] |
//!
//! The tokens of an input concatenate to exactly that input: each one's
//! slice, plus its fixed delimiters, is its source.
//!
//! Not modeled: `\catcode` changes made by the document (including through
//! `\makeatletter`), and `^^` notation outside control sequences, which
//! stays text. `\^^41b` reads as `\^^41` and `b`, though to TeX it is `\Ab`.

use rescribe_format_api::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok<'a> {
    /// Control sequence name without the backslash. Empty only for a
    /// backslash that ends the input.
    ControlSequence(&'a str),
    GroupOpen,
    GroupClose,
    /// Source between `$` and `$`.
    MathInline(&'a str),
    /// Source between `$$` and `$$`.
    MathDisplay(&'a str),
    /// A math shift whose closer is missing: everything from the `$` up to
    /// where TeX reports "Missing $ inserted" (a paragraph break, the end of
    /// the enclosing group or environment, or the end of input).
    UnclosedMath(&'a str),
    AlignTab,
    /// `~`, the only character that is active by default.
    Tie,
    /// One or more `#`, and the digit after them if there is one. Inside `n`
    /// nested definitions a parameter is written with `2^n` hashes.
    Parameter(&'a str),
    /// Comment text between `%` and the line end, both excluded.
    Comment(&'a str),
    /// Whitespace TeX discards: after a control word or control space, the
    /// line end of a comment, and indentation at the start of a line.
    Ignored(&'a str),
    /// Whitespace containing a blank line, which TeX reads as `\par`.
    ParBreak(&'a str),
    /// Ordinary characters, at most one source line, including its line end
    /// and the next line's indentation (together one space to TeX).
    Text(&'a str),
}

/// The window ends inside a token and more input may follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Incomplete;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    LineStart,
    Middle,
    /// TeX's "skipping blanks" state.
    AfterControlWord,
    AfterComment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lexer {
    /// Offset into the current window.
    pub(crate) pos: usize,
    state: State,
    at_is_letter: bool,
}

pub(crate) fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

pub(crate) fn is_special(b: u8) -> bool {
    matches!(b, b'\\' | b'{' | b'}' | b'$' | b'&' | b'%' | b'#' | b'~')
}

fn is_eol(b: u8) -> bool {
    matches!(b, b'\n' | b'\r')
}

/// Read-only scanning over a window whose end may not be the input's end.
#[derive(Clone, Copy)]
struct Window<'a> {
    src: &'a str,
    eof: bool,
}

impl<'a> Window<'a> {
    fn byte(self, i: usize) -> Result<Option<u8>, Incomplete> {
        match self.src.as_bytes().get(i) {
            Some(&b) => Ok(Some(b)),
            None if self.eof => Ok(None),
            None => Err(Incomplete),
        }
    }

    fn skip(self, mut i: usize, pred: impl Fn(u8) -> bool) -> Result<usize, Incomplete> {
        while let Some(b) = self.byte(i)? {
            if !pred(b) {
                break;
            }
            i += 1;
        }
        Ok(i)
    }

    /// Length of the line end at `i`, 0 if there is none.
    fn eol_len(self, i: usize) -> Result<usize, Incomplete> {
        Ok(match self.byte(i)? {
            Some(b'\n') => 1,
            Some(b'\r') if self.byte(i + 1)? == Some(b'\n') => 2,
            Some(b'\r') => 1,
            _ => 0,
        })
    }

    /// For the line end at `i`: the offset after it and the next line's
    /// indentation, or `None` if that next line is blank.
    fn single_line_end(self, i: usize) -> Result<Option<usize>, Incomplete> {
        let next = self.skip(i + self.eol_len(i)?, is_blank)?;
        Ok((self.eol_len(next)? == 0).then_some(next))
    }
}

impl Lexer {
    pub(crate) fn new() -> Self {
        Lexer {
            pos: 0,
            state: State::LineStart,
            at_is_letter: false,
        }
    }

    /// Reads `@` as a letter, as LaTeX does while loading `.cls`/`.sty` files.
    #[cfg(feature = "package-resolve")]
    pub(crate) fn for_package() -> Self {
        Lexer {
            at_is_letter: true,
            ..Self::new()
        }
    }

    /// Continues in the middle of a line at `pos`.
    pub(crate) fn jump(&mut self, pos: usize) {
        self.pos = pos;
        self.state = State::Middle;
    }

    fn is_letter(self, b: u8) -> bool {
        b.is_ascii_alphabetic() || (self.at_is_letter && b == b'@')
    }

    /// Consumes the whitespace TeX skips after a control word: blanks and at
    /// most one line end. A line end that starts a blank line stays, since
    /// that is a paragraph break.
    pub(crate) fn skip_after_control_word<'a>(
        &mut self,
        src: &'a str,
        eof: bool,
    ) -> Result<&'a str, Incomplete> {
        let w = Window { src, eof };
        let start = self.pos;
        let mut end = w.skip(start, is_blank)?;
        if w.eol_len(end)? > 0
            && let Some(next) = w.single_line_end(end)?
        {
            end = next;
        }
        self.jump(end);
        Ok(&src[start..end])
    }

    pub(crate) fn next<'a>(
        &mut self,
        src: &'a str,
        eof: bool,
    ) -> Result<Option<Tok<'a>>, Incomplete> {
        let w = Window { src, eof };
        let start = self.pos;
        match self.state {
            State::Middle => {}
            State::AfterControlWord => {
                let skipped = self.skip_after_control_word(src, eof)?;
                if !skipped.is_empty() {
                    return Ok(Some(Tok::Ignored(skipped)));
                }
            }
            State::AfterComment => {
                let eol = w.eol_len(start)?;
                if eol > 0 {
                    match w.single_line_end(start)? {
                        Some(next) => self.jump(next),
                        None => {
                            self.pos = start + eol;
                            self.state = State::LineStart;
                        }
                    }
                    return Ok(Some(Tok::Ignored(&src[start..self.pos])));
                }
                self.state = State::Middle;
            }
            State::LineStart => {
                let text = w.skip(start, is_blank)?;
                if w.eol_len(text)? > 0 {
                    return self.par_break(w).map(Some);
                }
                self.jump(text);
                if text > start {
                    return Ok(Some(Tok::Ignored(&src[start..text])));
                }
            }
        }
        let Some(b) = w.byte(start)? else {
            return Ok(None);
        };
        let single = |lexer: &mut Self, tok| {
            lexer.pos += 1;
            tok
        };
        Ok(Some(match b {
            b'\\' => self.control_sequence(w)?,
            b'{' => single(self, Tok::GroupOpen),
            b'}' => single(self, Tok::GroupClose),
            b'&' => single(self, Tok::AlignTab),
            b'~' => single(self, Tok::Tie),
            b'$' => self.math(w)?,
            b'#' => {
                let mut end = w.skip(start, |b| b == b'#')?;
                if w.byte(end)?.is_some_and(|b| b.is_ascii_digit()) {
                    end += 1;
                }
                self.pos = end;
                Tok::Parameter(&src[start..end])
            }
            b'%' => {
                self.pos = w.skip(start, |b| !is_eol(b))?;
                self.state = State::AfterComment;
                Tok::Comment(&src[start + 1..self.pos])
            }
            _ => self.text(w)?,
        }))
    }

    fn par_break<'a>(&mut self, w: Window<'a>) -> Result<Tok<'a>, Incomplete> {
        let start = self.pos;
        let end = w.skip(start, |b| is_blank(b) || is_eol(b))?;
        self.jump(end);
        Ok(Tok::ParBreak(&w.src[start..end]))
    }

    fn text<'a>(&mut self, w: Window<'a>) -> Result<Tok<'a>, Incomplete> {
        let start = self.pos;
        let mut end = w.skip(start, |b| !is_special(b) && !is_eol(b))?;
        if w.eol_len(end)? > 0 {
            match w.single_line_end(end)? {
                Some(next) => end = next,
                None if end == start => return self.par_break(w),
                None => {}
            }
        }
        self.pos = end;
        Ok(Tok::Text(&w.src[start..end]))
    }

    fn control_sequence<'a>(&mut self, w: Window<'a>) -> Result<Tok<'a>, Incomplete> {
        let name = self.pos + 1;
        let (end, state) = match w.byte(name)? {
            None => (name, State::Middle),
            Some(b) if self.is_letter(b) => (
                w.skip(name, |b| self.is_letter(b))?,
                State::AfterControlWord,
            ),
            Some(b) if is_blank(b) => (name + 1, State::AfterControlWord),
            Some(b) if is_eol(b) => (name + w.eol_len(name)?, State::LineStart),
            Some(b'^') if w.byte(name + 1)? == Some(b'^') => {
                let is_hex = |b: Option<u8>| matches!(b, Some(b'0'..=b'9' | b'a'..=b'f'));
                let first = w.byte(name + 2)?;
                let len = match first {
                    Some(b) if b.is_ascii() => {
                        if is_hex(first) && is_hex(w.byte(name + 3)?) {
                            4
                        } else {
                            3
                        }
                    }
                    _ => 1,
                };
                (name + len, State::Middle)
            }
            Some(_) => {
                let len = w.src[name..].chars().next().map_or(0, char::len_utf8);
                (name + len, State::Middle)
            }
        };
        self.pos = end;
        self.state = state;
        Ok(Tok::ControlSequence(&w.src[name..end]))
    }

    /// Braces protect `$`, as in `$a \mbox{if $b$}$`.
    fn math<'a>(&mut self, w: Window<'a>) -> Result<Tok<'a>, Incomplete> {
        let start = self.pos;
        let display = w.byte(start + 1)? == Some(b'$');
        let body = start + if display { 2 } else { 1 };
        let mut i = body;
        let mut braces = 0usize;
        let mut environments = 0usize;
        while let Some(b) = w.byte(i)? {
            match b {
                b'\\' => {
                    let name = i + 1;
                    i = match w.byte(name)? {
                        None => name,
                        Some(b) if self.is_letter(b) => w.skip(name, |b| self.is_letter(b))?,
                        // The rest of a multi-byte character is skipped below.
                        Some(_) => name + w.eol_len(name)?.max(1),
                    };
                    match &w.src.as_bytes()[name..i] {
                        b"begin" => environments += 1,
                        b"end" if environments == 0 => {
                            i = name - 1;
                            break;
                        }
                        b"end" => environments -= 1,
                        _ => {}
                    }
                }
                b'{' => {
                    braces += 1;
                    i += 1;
                }
                b'}' if braces == 0 => break,
                b'}' => {
                    braces -= 1;
                    i += 1;
                }
                b'%' => i = w.skip(i, |b| !is_eol(b))?,
                b'\n' | b'\r' => match w.single_line_end(i)? {
                    Some(next) => i = next,
                    None => break,
                },
                b'$' if braces == 0 && !display => {
                    self.pos = i + 1;
                    return Ok(Tok::MathInline(&w.src[body..i]));
                }
                b'$' if braces == 0 && w.byte(i + 1)? == Some(b'$') => {
                    self.pos = i + 2;
                    return Ok(Tok::MathDisplay(&w.src[body..i]));
                }
                _ => i += 1,
            }
        }
        self.pos = i;
        Ok(Tok::UnclosedMath(&w.src[start..i]))
    }
}

/// The tokens of an in-memory source.
#[derive(Debug, Clone)]
pub struct Tokens<'a> {
    src: &'a str,
    lexer: Lexer,
}

impl<'a> Tokens<'a> {
    pub fn new(src: &'a str) -> Self {
        Tokens {
            src,
            lexer: Lexer::new(),
        }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = (Tok<'a>, Span);

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.lexer.pos;
        let tok = self.lexer.next(self.src, true).ok().flatten()?;
        Some((tok, Span::new(start, self.lexer.pos)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok<'_>> {
        Tokens::new(src).map(|(tok, _)| tok).collect()
    }

    #[test]
    fn control_word_ignores_following_whitespace() {
        assert_eq!(
            toks("\\a \n b"),
            [
                Tok::ControlSequence("a"),
                Tok::Ignored(" \n "),
                Tok::Text("b")
            ]
        );
    }

    #[test]
    fn blank_line_after_control_word_is_a_paragraph_break() {
        assert_eq!(
            toks("\\a \n\nb"),
            [
                Tok::ControlSequence("a"),
                Tok::Ignored(" "),
                Tok::ParBreak("\n\n"),
                Tok::Text("b")
            ]
        );
    }

    #[test]
    fn control_symbols() {
        assert_eq!(
            toks("\\%\\é\\^^M\\^^5cx\\ a"),
            [
                Tok::ControlSequence("%"),
                Tok::ControlSequence("é"),
                Tok::ControlSequence("^^M"),
                Tok::ControlSequence("^^5c"),
                Tok::Text("x"),
                Tok::ControlSequence(" "),
                Tok::Text("a")
            ]
        );
    }

    #[test]
    fn comment_swallows_line_end_and_indentation() {
        assert_eq!(
            toks("a%c\r\n  b%\n\nd"),
            [
                Tok::Text("a"),
                Tok::Comment("c"),
                Tok::Ignored("\r\n  "),
                Tok::Text("b"),
                Tok::Comment(""),
                Tok::Ignored("\n"),
                Tok::ParBreak("\n"),
                Tok::Text("d")
            ]
        );
    }

    #[test]
    fn math_respects_braces_escapes_and_comments() {
        assert_eq!(
            toks("$a\\$\\mbox{$b$}% $\n$"),
            [Tok::MathInline("a\\$\\mbox{$b$}% $\n")]
        );
        assert_eq!(toks("$a$$b$"), [Tok::MathInline("a"), Tok::MathInline("b")]);
        assert_eq!(toks("$$a$b$$"), [Tok::MathDisplay("a$b")]);
    }

    #[test]
    fn unclosed_math_stops_at_paragraph_group_and_environment() {
        assert_eq!(toks("$a\n\nb")[0], Tok::UnclosedMath("$a"));
        assert_eq!(toks("$a}b")[0], Tok::UnclosedMath("$a"));
        assert_eq!(
            toks("$\\begin{x}\\end{x}\\end{y}")[0],
            Tok::UnclosedMath("$\\begin{x}\\end{x}")
        );
        assert_eq!(toks("$\\é")[0], Tok::UnclosedMath("$\\é"));
    }

    #[test]
    fn tie_is_a_token_of_its_own() {
        assert_eq!(toks("a~ b"), [Tok::Text("a"), Tok::Tie, Tok::Text(" b")]);
    }

    #[test]
    fn parameters() {
        assert_eq!(
            toks("#1##2#"),
            [
                Tok::Parameter("#1"),
                Tok::Parameter("##2"),
                Tok::Parameter("#")
            ]
        );
    }

    #[test]
    fn incomplete_at_window_end() {
        for src in ["\\foo", "$x", "abc", "%c", "a\n", "#", "\\", "\\^"] {
            assert_eq!(Lexer::new().next(src, false), Err(Incomplete), "{src:?}");
        }
    }
}
