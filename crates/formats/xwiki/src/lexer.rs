//! Token recognition over a window of the input.
//!
//! The rules are those of the reference grammar, `XWiki21Scanner.jj` in
//! `xwiki-rendering-wikimodel`; names in backquotes below are its tokens.

use std::borrow::Cow;

use crate::ast::Params;

/// The window ends before a token could be decided.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NeedMore;

pub(crate) type Lex<T> = Result<T, NeedMore>;

/// A window of the input. Positions are absolute offsets into the whole input.
#[derive(Clone, Copy)]
pub(crate) struct Src<'a> {
    buf: &'a [u8],
    /// Absolute offset of `buf[0]`.
    base: usize,
    /// Whether the window reaches the end of the input.
    eof: bool,
}

impl<'a> Src<'a> {
    pub fn complete(buf: &'a [u8]) -> Self {
        Src {
            buf,
            base: 0,
            eof: true,
        }
    }

    pub fn window(buf: &'a [u8], base: usize, eof: bool) -> Self {
        Src { buf, base, eof }
    }

    pub fn end(&self) -> usize {
        self.base + self.buf.len()
    }

    /// Byte at `pos`; `None` past the end of the input.
    #[inline]
    pub fn at(&self, pos: usize) -> Lex<Option<u8>> {
        match self.buf.get(pos - self.base) {
            Some(&b) => Ok(Some(b)),
            None if self.eof => Ok(None),
            None => Err(NeedMore),
        }
    }

    pub fn bytes(&self, start: usize, end: usize) -> &'a [u8] {
        &self.buf[start - self.base..end - self.base]
    }

    /// Invalid UTF-8 becomes U+FFFD.
    pub fn text(&self, start: usize, end: usize) -> Cow<'a, str> {
        String::from_utf8_lossy(self.bytes(start, end))
    }

    pub fn starts_with(&self, pos: usize, s: &[u8]) -> Lex<bool> {
        for (i, &b) in s.iter().enumerate() {
            if self.at(pos + i)? != Some(b) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// End of the run of spaces and tabs at `pos`.
    pub fn skip_spaces(&self, mut pos: usize) -> Lex<usize> {
        while matches!(self.at(pos)?, Some(b' ' | b'\t')) {
            pos += 1;
        }
        Ok(pos)
    }

    /// End of the run of `b` at `pos`.
    pub fn skip_run(&self, mut pos: usize, b: u8) -> Lex<usize> {
        while self.at(pos)? == Some(b) {
            pos += 1;
        }
        Ok(pos)
    }

    /// End of the run of ordinary (`CHAR`) bytes at `pos`.
    pub fn skip_word(&self, mut pos: usize) -> Lex<usize> {
        while self.at(pos)?.is_some_and(is_word) {
            pos += 1;
        }
        Ok(pos)
    }

    /// End of the line terminator at `pos`, if there is one.
    pub fn newline(&self, pos: usize) -> Lex<Option<usize>> {
        Ok(match self.at(pos)? {
            Some(b'\n') => Some(pos + 1),
            Some(b'\r') if self.at(pos + 1)? == Some(b'\n') => Some(pos + 2),
            Some(b'\r') => Some(pos + 1),
            _ => None,
        })
    }
}

/// `CHAR`: neither markup punctuation nor whitespace.
pub(crate) fn is_word(b: u8) -> bool {
    !matches!(b, b' ' | b'\t' | b'\n' | b'\r') && !b.is_ascii_punctuation()
}

/// States visited by the unbounded scans, so that a position known to lead to
/// no closer is not scanned again.
///
/// A mark means "fails from here", so a scan that succeeds or runs out of input
/// must take back its own with [`Marks::undo`]: its token may be scanned again.
#[derive(Default)]
struct Marks {
    base: usize,
    bits: Vec<u8>,
    /// What the current scan marked, from `trail_start` on: the distance from
    /// the previous position in the upper five bits, the state in the others.
    trail: Vec<u8>,
    trail_start: usize,
    last: usize,
}

impl Marks {
    fn begin(&mut self, pos: usize) {
        self.trail.clear();
        if pos < self.base || pos >= self.base + self.bits.len() {
            self.base = pos;
            self.bits.clear();
        }
    }

    /// Mark `(pos, state)`; true if it was marked already. `state` is one bit
    /// below 8, and a scan advances by less than 32 bytes at a time.
    fn visit(&mut self, pos: usize, state: u8) -> bool {
        let i = pos - self.base;
        if i >= self.bits.len() {
            self.bits.resize(i + 1, 0);
        }
        let seen = self.bits[i] & state != 0;
        if !seen {
            if self.trail.is_empty() {
                self.trail_start = pos;
                self.last = pos;
            }
            self.trail.push(((pos - self.last) as u8) << 3 | state);
            self.last = pos;
            self.bits[i] |= state;
        }
        seen
    }

    fn undo(&mut self) {
        let mut pos = self.trail_start;
        for step in self.trail.drain(..) {
            pos += usize::from(step >> 3);
            self.bits[pos - self.base] &= !(step & 7);
        }
    }
}

/// Scans whose length is not bounded by a line or word.
#[derive(Default)]
pub(crate) struct Scanner {
    params: Marks,
    macros: Marks,
    refs: Marks,
    /// No `]]` follows this offset.
    no_close_after: Option<usize>,
    /// No freestanding URI starts before this offset.
    no_uri_before: usize,
}

/// `MACRO_START` or `MACRO_EMPTY`.
#[derive(Clone, Copy)]
pub(crate) struct MacroStart {
    pub name: (usize, usize),
    pub params: (usize, usize),
    pub self_closing: bool,
    pub end: usize,
}

/// Content of a macro or verbatim construct, up to its closer or the end of
/// the input.
#[derive(Clone, Copy)]
pub(crate) struct Content {
    pub range: (usize, usize),
    pub closed: bool,
    pub end: usize,
}

impl Scanner {
    /// `PARAMS`: end of the `(% ... %)` at `pos`.
    pub fn params(&mut self, s: Src<'_>, pos: usize) -> Lex<Option<usize>> {
        if !s.starts_with(pos, b"(%")? {
            return Ok(None);
        }
        self.params.begin(pos);
        let result = Self::params_from(&mut self.params, s, pos + 2);
        if !matches!(result, Ok(None)) {
            self.params.undo();
        }
        result
    }

    fn params_from(marks: &mut Marks, s: Src<'_>, mut i: usize) -> Lex<Option<usize>> {
        loop {
            if marks.visit(i, 1) {
                return Ok(None);
            }
            i += match s.at(i)? {
                None => return Ok(None),
                Some(b'~') => 2,
                Some(b'%') => match s.at(i + 1)? {
                    Some(b')') => return Ok(Some(i + 2)),
                    Some(b'~') => 3,
                    _ => 2,
                },
                Some(_) => 1,
            };
            if i > s.end() {
                s.at(i)?;
                return Ok(None);
            }
        }
    }

    /// `MACRO_START` / `MACRO_EMPTY` at `pos`.
    pub fn macro_start(&mut self, s: Src<'_>, pos: usize) -> Lex<Option<MacroStart>> {
        if !s.starts_with(pos, b"{{")? {
            return Ok(None);
        }
        let name_start = pos + 2;
        let name_end = macro_name(s, name_start)?;
        if name_end == name_start {
            return Ok(None);
        }
        let name = (name_start, name_end);
        for (closer, self_closing) in [(&b"}}"[..], false), (&b"/}}"[..], true)] {
            if s.starts_with(name_end, closer)? {
                return Ok(Some(MacroStart {
                    name,
                    params: (name_end, name_end),
                    self_closing,
                    end: name_end + closer.len(),
                }));
            }
        }
        let params_start = match s.at(name_end)? {
            Some(b' ' | b'\t') => name_end + 1,
            _ => match s.newline(name_end)? {
                Some(e) => e,
                None => return Ok(None),
            },
        };
        self.macros.begin(pos);
        let result = Self::macro_params(&mut self.macros, s, params_start);
        if !matches!(result, Ok(None)) {
            self.macros.undo();
        }
        Ok(result?.map(|(params_end, end, self_closing)| MacroStart {
            name,
            params: (params_start, params_end),
            self_closing,
            end,
        }))
    }

    /// `MACRO_PARAMS` and the closer: `(params end, token end, self-closing)`.
    fn macro_params(
        marks: &mut Marks,
        s: Src<'_>,
        mut i: usize,
    ) -> Lex<Option<(usize, usize, bool)>> {
        const PLAIN: u8 = 1;
        let mut state = PLAIN;
        let mut quote = 0;
        let mut after_slash = false;
        loop {
            if marks.visit(i, state) {
                return Ok(None);
            }
            let Some(b) = s.at(i)? else {
                return Ok(None);
            };
            let slash = state == PLAIN && b == b'/';
            i += match b {
                b'~' => 2,
                _ if state != PLAIN => {
                    if b == quote {
                        state = PLAIN;
                    }
                    1
                }
                b'"' | b'\'' => {
                    quote = b;
                    state = if b == b'"' { 2 } else { 4 };
                    1
                }
                b'}' => match s.at(i + 1)? {
                    Some(b'}') => {
                        let end = if after_slash { i - 1 } else { i };
                        return Ok(Some((end, i + 2, after_slash)));
                    }
                    Some(b'~') => 3,
                    _ => 2,
                },
                _ => 1,
            };
            after_slash = slash;
            if i > s.end() {
                s.at(i)?;
                return Ok(None);
            }
        }
    }

    /// Content of the macro called `name`, starting at `pos`. Same-named macros
    /// nest. The reference grammar also counts a nested `{{name x/}}` as a level,
    /// which leaves the outer macro unclosed; here only `{{name x}}` is one.
    pub fn macro_content(&mut self, s: Src<'_>, name: &[u8], pos: usize) -> Lex<Content> {
        let mut depth = 1usize;
        let mut i = pos;
        loop {
            match s.at(i)? {
                None => {
                    return Ok(Content {
                        range: (pos, i),
                        closed: false,
                        end: i,
                    });
                }
                Some(b'~') => {
                    i += match s.at(i + 1)? {
                        None | Some(b' ' | b'\t' | b'\r' | b'\n') => 1,
                        Some(_) => 2,
                    }
                }
                Some(b'{') => {
                    if let Some((close_name, end)) = macro_end(s, i)? {
                        if s.bytes(close_name.0, close_name.1) == name {
                            depth -= 1;
                            if depth == 0 {
                                return Ok(Content {
                                    range: (pos, i),
                                    closed: true,
                                    end,
                                });
                            }
                        }
                        i = end;
                    } else if let Some(start) = self.macro_start(s, i)? {
                        if !start.self_closing && s.bytes(start.name.0, start.name.1) == name {
                            depth += 1;
                        }
                        i = start.end;
                    } else {
                        i += 1;
                    }
                }
                Some(_) => i += 1,
            }
        }
    }

    /// Content of a verbatim construct whose `{{{` ends at `pos`. Verbatim
    /// nests.
    pub fn verbatim_content(&mut self, s: Src<'_>, pos: usize) -> Lex<Content> {
        let mut depth = 1usize;
        let mut i = pos;
        loop {
            match s.at(i)? {
                None => {
                    let end = i.min(s.end());
                    return Ok(Content {
                        range: (pos, end),
                        closed: false,
                        end,
                    });
                }
                Some(b'~') => i += 2,
                Some(b @ (b'{' | b'}')) => {
                    let mut n = 1;
                    while n < 3 && s.at(i + n)? == Some(b) {
                        n += 1;
                    }
                    if n == 3 && b == b'{' {
                        depth += 1;
                    } else if n == 3 {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(Content {
                                range: (pos, i),
                                closed: true,
                                end: i + 3,
                            });
                        }
                    }
                    i += n;
                }
                Some(_) => i += 1,
            }
        }
    }

    /// `REFERENCE`: end of the `[[ ... ]]` at `pos`. A nested `[[image:...]]` is
    /// skipped as a unit if a closer still follows it.
    pub fn reference(&mut self, s: Src<'_>, pos: usize) -> Lex<Option<usize>> {
        if !s.starts_with(pos, b"[[")? {
            return Ok(None);
        }
        self.refs.begin(pos);
        match Self::reference_from(&mut self.refs, s, pos + 2) {
            Err(need) => {
                self.refs.undo();
                Err(need)
            }
            Ok(Some(end)) => Ok(Some(end)),
            Ok(None) => self.first_close(s, pos + 2),
        }
    }

    /// End of the first unescaped `]]` from `pos`. A mark only rules out
    /// closers that come after nested images.
    fn first_close(&mut self, s: Src<'_>, pos: usize) -> Lex<Option<usize>> {
        if self.no_close_after.is_some_and(|p| pos >= p) {
            return Ok(None);
        }
        let mut i = pos;
        loop {
            i += match s.at(i)? {
                None => {
                    self.no_close_after = Some(pos);
                    return Ok(None);
                }
                Some(b'~') => 2,
                Some(b']') => match s.at(i + 1)? {
                    Some(b']') => return Ok(Some(i + 2)),
                    Some(b'~') => 3,
                    _ => 2,
                },
                Some(_) => 1,
            };
        }
    }

    fn reference_from(marks: &mut Marks, s: Src<'_>, mut i: usize) -> Lex<Option<usize>> {
        let mut in_image = false;
        // Where the token ends if nested images are not treated as units.
        let mut first_close = None;
        loop {
            if marks.visit(i, if in_image { 2 } else { 1 }) {
                return Ok(first_close);
            }
            i += match s.at(i)? {
                None => return Ok(first_close),
                Some(b'~') => 2,
                Some(b']') => match s.at(i + 1)? {
                    Some(b']') if in_image => {
                        first_close = first_close.or(Some(i + 2));
                        in_image = false;
                        2
                    }
                    Some(b']') => {
                        marks.undo();
                        return Ok(Some(i + 2));
                    }
                    Some(b'~') => 3,
                    _ => 2,
                },
                Some(b'[') if !in_image && s.starts_with(i, b"[[image:")? => {
                    in_image = true;
                    8
                }
                Some(_) => 1,
            };
            if i > s.end() {
                s.at(i)?;
                return Ok(first_close);
            }
        }
    }

    /// `D_IMAGE`, `D_ATTACH` or `D_XWIKI_URI` at `pos`, which must be the start
    /// of a word.
    pub fn freestanding(&mut self, s: Src<'_>, pos: usize) -> Lex<Option<Freestanding>> {
        for (prefix, kind) in [
            (&b"image:"[..], Freestanding::Image as fn(usize) -> _),
            (&b"attach:"[..], Freestanding::Link as fn(usize) -> _),
        ] {
            if s.starts_with(pos, prefix)? {
                let start = pos + prefix.len();
                let end = resource_name(s, start)?;
                // The reference accepts an empty name here, which would turn
                // the prose "image: ..." into a broken image.
                return Ok((end > start).then(|| kind(end)));
            }
        }
        Ok(self.uri(s, pos)?.map(Freestanding::Link))
    }

    fn uri(&mut self, s: Src<'_>, pos: usize) -> Lex<Option<usize>> {
        if s.starts_with(pos, b"mailto:")? {
            let start = pos + 7;
            let end = if s.at(start)? == Some(b'/') {
                uri_run(s, start, uri_path)?
            } else {
                // At least two characters, without a colon in the first segment.
                let segment = uri_run(s, start, |b| b != b'/' && b != b':' && uri_path(b))?;
                if segment < start + 2 {
                    return Ok(None);
                }
                if s.at(segment)? == Some(b'/') {
                    uri_run(s, segment, uri_path)?
                } else {
                    segment
                }
            };
            return uri_tail(s, end).map(Some);
        }
        if pos < self.no_uri_before || !s.at(pos)?.is_some_and(|b| b.is_ascii_alphabetic()) {
            return Ok(None);
        }
        let mut i = pos;
        loop {
            match s.at(i)? {
                Some(b) if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.') => i += 1,
                Some(b':') if s.at(i + 1)?.is_some_and(|b| b.is_ascii_alphabetic()) => i += 1,
                Some(b':') if s.starts_with(i, b"://")? => break,
                _ => {
                    self.no_uri_before = i;
                    return Ok(None);
                }
            }
        }
        let host = i + 3;
        let authority = |b| b != b'/' && b != b':' && b != b'@' && uri_path(b);
        let mut end = uri_run(s, host, authority)?;
        let user = uri_run(s, host, |b| b == b':' || authority(b))?;
        if s.at(user)? == Some(b'@') {
            end = uri_run(s, user + 1, authority)?;
        }
        if s.at(end)? == Some(b':') {
            let port = uri_run(s, end + 1, |b| b.is_ascii_digit())?;
            if port > end + 1 {
                end = port;
            }
        }
        if s.at(end)? == Some(b'/') {
            end = uri_run(s, end, uri_path)?;
        }
        uri_tail(s, end).map(Some)
    }
}

/// A construct written without brackets, with the offset of its end.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Freestanding {
    Link(usize),
    Image(usize),
}

/// End of a freestanding `image:` / `attach:` name.
fn resource_name(s: Src<'_>, mut i: usize) -> Lex<usize> {
    loop {
        match s.at(i)? {
            None | Some(b' ' | b'\t' | b'\n' | b'\r') => return Ok(i),
            Some(b'~') if s.at(i + 1)?.is_some_and(|b| b != b'\n' && b != b'\r') => i += 2,
            Some(_) => i += 1,
        }
    }
}

/// Characters of a URI path (`URI_PCHAR` and `/`), except `%`. A comma is not
/// one of them in the reference grammar.
fn uri_path(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b';'
                | b'='
                | b':'
                | b'@'
                | b'/'
        )
}

/// End of the run of bytes satisfying `accept`, or percent escapes, at `i`.
fn uri_run(s: Src<'_>, mut i: usize, accept: impl Fn(u8) -> bool) -> Lex<usize> {
    let digits_only = !accept(b'a');
    loop {
        match s.at(i)? {
            Some(b'%') if !digits_only => {
                for k in 1..3 {
                    if !s.at(i + k)?.is_some_and(|b| b.is_ascii_hexdigit()) {
                        return Ok(i);
                    }
                }
                i += 3;
            }
            Some(b) if accept(b) => i += 1,
            _ => return Ok(i),
        }
    }
}

/// End of the optional query and fragment at `i`.
fn uri_tail(s: Src<'_>, mut i: usize) -> Lex<usize> {
    if s.at(i)? == Some(b'?') {
        i = uri_run(s, i + 1, |b| b == b'?' || uri_path(b))?;
    }
    if s.at(i)? == Some(b'#') {
        i = uri_run(s, i + 1, |b| b == b'?' || uri_path(b))?;
    }
    Ok(i)
}

/// `MACRO_NAME`: end of the name at `pos`; `pos` itself if there is none.
fn macro_name(s: Src<'_>, pos: usize) -> Lex<usize> {
    let mut end = s.skip_word(pos)?;
    if end == pos {
        return Ok(pos);
    }
    while matches!(s.at(end)?, Some(b'-' | b'_' | b'.' | b':')) {
        let next = s.skip_word(end + 1)?;
        if next == end + 1 {
            break;
        }
        end = next;
    }
    Ok(end)
}

/// `MACRO_END` at `pos`: name range and end.
fn macro_end(s: Src<'_>, pos: usize) -> Lex<Option<((usize, usize), usize)>> {
    if !s.starts_with(pos, b"{{/")? {
        return Ok(None);
    }
    let name = (pos + 3, macro_name(s, pos + 3)?);
    if name.0 == name.1 {
        return Ok(None);
    }
    let close = s.skip_spaces(name.1)?;
    Ok(s.starts_with(close, b"}}")?.then_some((name, close + 2)))
}

/// Macro content without the line terminators next to the tags.
pub(crate) fn trim_macro_content(s: Src<'_>, (start, end): (usize, usize)) -> (usize, usize) {
    let b = s.bytes(start, end);
    let lead = match b {
        [b'\r', b'\n', ..] => 2,
        [b'\n' | b'\r', ..] => 1,
        _ => 0,
    };
    let trail = match &b[lead..] {
        [.., b'\r', b'\n'] => 2,
        [.., b'\n' | b'\r'] => 1,
        _ => 0,
    };
    (start + lead, end - trail)
}

/// Verbatim content with escaped `{{{` and `}}}` resolved. Other tildes are
/// literal.
pub(crate) fn unescape_verbatim(content: Cow<'_, str>) -> Cow<'_, str> {
    let b = content.as_bytes();
    if !b.contains(&b'~') {
        return content;
    }
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'~' {
            out.push(b[i]);
            i += 1;
        } else if let Some((brace, end)) = escaped_triple(b, i + 1) {
            out.extend([brace; 3]);
            i = end;
        } else {
            out.push(b'~');
            if let Some(&next) = b.get(i + 1) {
                out.push(next);
            }
            i += 2;
        }
    }
    Cow::Owned(String::from_utf8_lossy(&out).into_owned())
}

/// Three equal braces at `i`, the last two optionally escaped.
fn escaped_triple(b: &[u8], mut i: usize) -> Option<(u8, usize)> {
    let brace = *b.get(i)?;
    if brace != b'{' && brace != b'}' {
        return None;
    }
    i += 1;
    for _ in 0..2 {
        if b.get(i) == Some(&b'~') {
            i += 1;
        }
        if b.get(i) != Some(&brace) {
            return None;
        }
        i += 1;
    }
    Some((brace, i))
}

/// Decode `key="value"` pairs, as found in `(% %)`, after `||` in links and
/// images, and in macro tags.
pub fn parse_params(source: &str) -> Params {
    let b = source.as_bytes();
    let mut params = Params::new();
    let mut i = 0;
    let skip_space = |mut i: usize| {
        while b.get(i).is_some_and(|c| c.is_ascii_whitespace()) {
            i += 1;
        }
        i
    };
    loop {
        i = skip_space(i);
        if i >= b.len() {
            return params;
        }
        let (key, after_key) = param_token(b, i, true);
        let eq = skip_space(after_key);
        if b.get(eq) == Some(&b'=') {
            let (value, end) = param_token(b, skip_space(eq + 1), false);
            params.push((key, value));
            i = end;
        } else {
            params.push((key, String::new()));
            i = after_key;
        }
    }
}

/// A quoted or bare token at `i`, unescaped, and its end. An unclosed quote
/// extends to the end.
fn param_token(b: &[u8], mut i: usize, is_key: bool) -> (String, usize) {
    let quote = b.get(i).copied().filter(|c| matches!(c, b'"' | b'\''));
    if quote.is_some() {
        i += 1;
    }
    let mut out = Vec::new();
    while let Some(&c) = b.get(i) {
        match c {
            b'~' if i + 1 < b.len() => {
                out.push(b[i + 1]);
                i += 2;
                continue;
            }
            _ if Some(c) == quote => {
                i += 1;
                break;
            }
            _ if quote.is_none()
                && (c.is_ascii_whitespace()
                    || is_key && (c == b'=' && !out.is_empty() || matches!(c, b'"' | b'\''))) =>
            {
                break;
            }
            _ => out.push(c),
        }
        i += 1;
    }
    (String::from_utf8_lossy(&out).into_owned(), i)
}

/// Text assembled from the input, remembering where each byte came from.
#[derive(Default)]
pub(crate) struct Unescaped {
    pub text: Vec<u8>,
    /// Input offset of each byte of `text`.
    pub at: Vec<usize>,
}

impl Unescaped {
    fn push(&mut self, b: u8, at: usize) {
        self.text.push(b);
        self.at.push(at);
    }

    fn extend(&mut self, b: &[u8], from: usize, to: usize, base: usize) {
        for (i, &byte) in b.iter().enumerate().take(to).skip(from) {
            self.push(byte, base + i);
        }
    }
}

/// The parts of `label>>url||params`, one level of escaping removed from the
/// label and URL.
pub(crate) struct Reference<'a> {
    pub label: Option<Unescaped>,
    pub url: Vec<u8>,
    pub params: &'a [u8],
}

/// Split the inside of a `REFERENCE` that starts at offset `base`.
pub(crate) fn split_reference(b: &[u8], base: usize) -> Reference<'_> {
    let last_close = last_unescaped_close(b);
    let mut label = Unescaped::default();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'~' => {
                if i + 1 < b.len() {
                    label.push(b[i + 1], base + i + 1);
                }
                i += 2;
            }
            c @ (b'>' | b'|') if b.get(i + 1) == Some(&c) => {
                let run = b[i..].iter().take_while(|&&x| x == c).count();
                label.extend(b, i, i + run - 2, base);
                i += run;
                if c == b'|' {
                    return Reference {
                        label: None,
                        url: label.text,
                        params: &b[i..],
                    };
                }
                let (url, params) = split_url(b, i);
                return Reference {
                    label: Some(label),
                    url,
                    params,
                };
            }
            // A link within the label keeps its escapes: the label is parsed
            // again on its own.
            b'[' if b.get(i + 1) == Some(&b'[') => {
                let end = match last_close {
                    Some(last) if last > i => inner_link_end(b, i + 2),
                    _ => None,
                };
                let end = end.unwrap_or(i + 2);
                label.extend(b, i, end, base);
                i = end;
            }
            c => {
                label.push(c, base + i);
                i += 1;
            }
        }
    }
    Reference {
        label: None,
        url: label.text,
        params: &[],
    }
}

fn split_url(b: &[u8], mut i: usize) -> (Vec<u8>, &[u8]) {
    let mut url = Vec::new();
    while i < b.len() {
        match b[i] {
            b'~' => {
                url.extend(b.get(i + 1));
                i += 2;
            }
            b'|' if b.get(i + 1) == Some(&b'|') => {
                let run = b[i..].iter().take_while(|&&x| x == b'|').count();
                url.extend(std::iter::repeat_n(b'|', run - 2));
                return (url, &b[i + run..]);
            }
            c => {
                url.push(c);
                i += 1;
            }
        }
    }
    (url, &[])
}

fn last_unescaped_close(b: &[u8]) -> Option<usize> {
    let mut last = None;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'~' => i += 2,
            b']' if b.get(i + 1) == Some(&b']') => {
                last = Some(i);
                i += 2;
            }
            _ => i += 1,
        }
    }
    last
}

/// End of the link whose content starts at `i`; if links are unbalanced, the
/// last `]]`.
fn inner_link_end(b: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut end = None;
    while i < b.len() {
        match b[i] {
            b'~' => i += 2,
            b'[' if b.get(i + 1) == Some(&b'[') => {
                depth += 1;
                i += 2;
            }
            b']' if b.get(i + 1) == Some(&b']') => {
                depth -= 1;
                i += 2;
                end = Some(i);
                if depth == 0 {
                    break;
                }
            }
            _ => i += 1,
        }
    }
    end
}
