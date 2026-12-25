//! Inline parser.
//!
//! The order is MediaWiki's: links pair up first, then apostrophes within each
//! line, and what results is a stream of opening and closing tags that need not
//! nest. [`Emitter`] nests them the way MediaWiki's HTML repair stage does.
//! Each pass over the tokens is linear.

use std::borrow::Cow;

use crate::ast::{Diagnostic, HtmlTag, LinkKind, MAX_DEPTH, Severity, Span};
use crate::lex::{
    BLOCK_TAGS, INLINE_TAGS, Src, bare_url, decode, entity_at, image_name, is_image_option, known,
    magic_word, scheme_len, tag_at, take_attr, trim_url, url_end,
};
use crate::scan::{Mark, MarkKind};
use crate::sink::{Container, Sink};

const NONE: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Lit,
    Char(char),
    Newline,
    Quote,
    Open(&'static str),
    Close(&'static str),
    Br,
    Wbr,
    /// `[[target|`
    LinkOpen,
    /// `[[target]]` and its trail
    LinkAtom,
    /// `[[File:target|`
    ImageOpen,
    ImageAtom,
    /// `[url `
    ExternalOpen,
    RBracket,
    Pipe,
    Bare,
    Mark(usize),
    RefOpen(usize),
    RefClose,
    Magic,
    /// The second bracket of a matched `]]`.
    Skip,
    /// A link inside a link, which is text.
    LinkText,
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    OpenI,
    OpenB,
    CloseI,
    CloseB,
}

type Ops = [Option<Op>; 3];

#[derive(Clone, Copy)]
struct Tok {
    kind: Kind,
    a: usize,
    b: usize,
    /// Attributes, link target or URL.
    inner: (usize, usize),
    /// The matching opener or closer. For a pipe that ends an image caption,
    /// the image's closer.
    partner: usize,
    /// For a matched `ImageOpen`, the first caption token.
    caption: usize,
    /// For a `LinkAtom`, where its `]]` starts.
    close: usize,
    /// For a quote run: apostrophes that are text before and after the markup.
    lead: usize,
    post: usize,
    ops: Ops,
}

struct Tokens<'a, 'm> {
    src: Src<'a>,
    marks: &'m [Mark],
    start: usize,
    end: usize,
    /// The two bytes before `start`, nearest first.
    before: [u8; 2],
    toks: Vec<Tok>,
    diagnostics: Vec<Diagnostic>,
}

/// Parse `range`. `before` holds the two bytes before it, nearest first, as far
/// as they count for apostrophes.
pub(crate) fn parse<'a, S: Sink<'a>>(
    src: Src<'a>,
    marks: &[Mark],
    range: (usize, usize),
    before: [u8; 2],
    pre: bool,
    sink: &mut S,
) {
    let mut tokens = Tokens::new(src, marks, range, before);
    let closes = tokens.pair_all(pre);
    for d in tokens.diagnostics.drain(..) {
        sink.diagnostic(d);
    }
    Emitter {
        run: TextRun {
            src,
            span: None,
            owned: None,
        },
        t: tokens,
        sink,
        stack: Vec::new(),
        reopen: Vec::new(),
    }
    .emit(&closes);
}

/// The `:` in `; term : description`: the first one outside links, tags and
/// apostrophe markup, which MediaWiki has turned into tags by then.
pub(crate) fn find_colon(
    src: Src<'_>,
    marks: &[Mark],
    range: (usize, usize),
    before: [u8; 2],
) -> Option<usize> {
    let mut t = Tokens::new(src, marks, range, before);
    let closes = t.pair_all(false);
    let mut depth = 0usize;
    let mut i = 0;
    while let Some(tok) = t.toks.get(i) {
        depth = depth.saturating_sub(closes[i].iter().flatten().count());
        let matched = tok.partner != NONE;
        match tok.kind {
            Kind::Lit | Kind::LinkOpen | Kind::ImageOpen if !matched => {
                let mut p = tok.a;
                while p < tok.b {
                    match src.at(p) {
                        b':' if depth == 0 => return Some(p),
                        b'<' => {
                            if let Some(tag) = tag_at(src, p, tok.b)
                                && known(BLOCK_TAGS, src.bytes(tag.name.0, tag.name.1)).is_some()
                            {
                                if tag.closing {
                                    depth = depth.saturating_sub(1);
                                } else if !tag.self_closing {
                                    depth += 1;
                                }
                                p = tag.end;
                                continue;
                            }
                        }
                        _ => {}
                    }
                    p += 1;
                }
            }
            Kind::Quote => {
                for op in tok.ops.iter().flatten() {
                    match op {
                        Op::OpenI | Op::OpenB => depth += 1,
                        Op::CloseI | Op::CloseB => depth = depth.saturating_sub(1),
                    }
                }
            }
            Kind::Open(_) => depth += 1,
            Kind::Close(_) => depth = depth.saturating_sub(1),
            Kind::ExternalOpen if matched => depth += 1,
            Kind::RBracket if matched => depth = depth.saturating_sub(1),
            Kind::LinkOpen | Kind::ImageOpen | Kind::RefOpen(_) => i = tok.partner,
            _ => {}
        }
        i += 1;
    }
    None
}

impl<'a, 'm> Tokens<'a, 'm> {
    fn new(src: Src<'a>, marks: &'m [Mark], (start, end): (usize, usize), before: [u8; 2]) -> Self {
        Tokens {
            src,
            marks,
            start,
            end,
            before,
            toks: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Run the pairing passes. Returns, per token, the apostrophe markup that
    /// ends before it for want of a closer.
    fn pair_all(&mut self, pre: bool) -> Vec<Ops> {
        self.scan(pre);
        self.match_links();
        self.flatten_links();
        self.match_quotes()
    }

    fn push(&mut self, kind: Kind, a: usize, b: usize, inner: (usize, usize)) {
        self.toks.push(Tok {
            kind,
            a,
            b,
            inner,
            partner: NONE,
            caption: NONE,
            close: NONE,
            lead: 0,
            post: 0,
            ops: [None; 3],
        });
    }

    fn pair(&mut self, open: usize, close: usize) {
        self.toks[open].partner = close;
        self.toks[close].partner = open;
    }

    fn template_at(&self, i: usize) -> Option<usize> {
        let k = self.marks.partition_point(|m| m.start < i);
        let m = self.marks.get(k)?;
        (m.start == i && m.kind == MarkKind::Template).then_some(m.end)
    }

    // ── Pass 1: tokens ──────────────────────────────────────────────────────

    fn scan(&mut self, pre: bool) {
        let src = self.src;
        let (mut i, mut lit) = (self.start, self.start);
        let mut next_mark = 0;
        // Content end and tag end of the `<ref>` being scanned, and its token.
        let mut in_ref: Option<(usize, usize, usize)> = None;
        while i < self.end {
            let lim = in_ref.map_or(self.end, |r| r.0);
            if let Some((_, end, open)) = in_ref
                && i >= lim
            {
                self.flush(lit, i);
                self.push(Kind::RefClose, i, end, (i, end));
                self.pair(open, self.toks.len() - 1);
                in_ref = None;
                (i, lit) = (end, end);
                continue;
            }
            while next_mark < self.marks.len() && self.marks[next_mark].start < i {
                next_mark += 1;
            }
            if let Some(m) = self.marks.get(next_mark)
                && m.start == i
                && m.is_opaque()
            {
                let m = *m;
                self.flush(lit, i);
                if m.kind == MarkKind::Ref
                    && let Some((a, b)) = m.inner
                {
                    self.push(Kind::RefOpen(next_mark), i, a, m.attrs);
                    in_ref = Some((b, m.end, self.toks.len() - 1));
                    i = a;
                } else {
                    self.push(Kind::Mark(next_mark), i, m.end, m.attrs);
                    i = m.end;
                }
                lit = i;
                continue;
            }
            let before = self.toks.len();
            // Each arm pushes one token starting at `from` and ending at
            // `next`, or none, which leaves the byte in the literal run.
            let mut from = i;
            let mut next = i + 1;
            match src.at(i) {
                b'\'' => {
                    let n = src.run(b'\'', i, lim);
                    next = i + n;
                    if n >= 2 {
                        self.flush(lit, i);
                        self.push(Kind::Quote, i, next, (i, next));
                        let lead = match n {
                            4 => 1,
                            n if n > 5 => n - 5,
                            _ => 0,
                        };
                        self.toks.last_mut().expect("just pushed").lead = lead;
                    }
                }
                b'<' => {
                    if let Some(tag) = tag_at(src, i, lim) {
                        let name = src.bytes(tag.name.0, tag.name.1);
                        let end = tag.end;
                        if let Some(name) = known(INLINE_TAGS, name) {
                            self.flush(lit, i);
                            if tag.closing {
                                self.push(Kind::Close(name), i, end, (i, end));
                            } else {
                                self.push(Kind::Open(name), i, end, tag.attrs);
                                if tag.self_closing {
                                    self.push(Kind::Close(name), end, end, (end, end));
                                }
                            }
                        } else if name.eq_ignore_ascii_case(b"br") {
                            self.flush(lit, i);
                            self.push(Kind::Br, i, end, tag.attrs);
                        } else if name.eq_ignore_ascii_case(b"wbr") && !tag.closing {
                            self.flush(lit, i);
                            self.push(Kind::Wbr, i, end, tag.attrs);
                        }
                        next = end;
                    }
                }
                b'&' => {
                    if let Some((end, c)) = entity_at(src, i, lim) {
                        self.flush(lit, i);
                        self.push(Kind::Char(c), i, end, (i, end));
                        next = end;
                    }
                }
                b'[' => {
                    if let Some(end) = self.bracket(i, lit, lim) {
                        next = end;
                    }
                }
                b']' => {
                    self.flush(lit, i);
                    self.push(Kind::RBracket, i, next, (i, next));
                }
                b'|' => {
                    self.flush(lit, i);
                    self.push(Kind::Pipe, i, next, (i, next));
                }
                c @ (b'\n' | b'\r') if c == b'\n' || src.at(i + 1) == b'\n' => {
                    if c == b'\r' {
                        next += 1;
                    }
                    if pre {
                        next += usize::from(next < lim && src.at(next) == b' ');
                    } else {
                        while next < lim && matches!(src.at(next), b' ' | b'\t') {
                            next += 1;
                        }
                    }
                    self.flush(lit, i);
                    self.push(Kind::Newline, i, next, (i, next));
                }
                b'_' => {
                    if let Some(end) = magic_word(src, i, lim) {
                        self.flush(lit, i);
                        self.push(Kind::Magic, i, end, (i, end));
                        next = end;
                    }
                }
                b':' => {
                    if let Some((a, b)) = bare_url(src, i, lit, lim) {
                        self.flush(lit, a);
                        self.push(Kind::Bare, a, b, (a, b));
                        from = a;
                        next = b;
                    }
                }
                _ => {}
            }
            if self.toks.len() > before {
                lit = next;
            }
            debug_assert!(next > from);
            i = next;
        }
        self.flush(lit, self.end);
        if let Some((_, end, open)) = in_ref {
            self.push(Kind::RefClose, self.end, end, (end, end));
            self.pair(open, self.toks.len() - 1);
        }
    }

    fn flush(&mut self, a: usize, b: usize) {
        if a < b {
            self.push(Kind::Lit, a, b, (a, b));
        }
    }

    /// Tokenize the link opener at the `[` at `i`, returning where it ends.
    fn bracket(&mut self, i: usize, lit: usize, lim: usize) -> Option<usize> {
        let src = self.src;
        if src.at(i + 1) == b'[' {
            return self.internal(i, lit, lim);
        }
        let start = i + 1;
        let scheme = if src.starts_with(start, b"//") {
            2
        } else {
            scheme_len(src, start, lim)
        };
        if scheme == 0 {
            return None;
        }
        let mut end = url_end(src, start + scheme, lim);
        while let Some(after) = self.template_at(end) {
            end = url_end(src, after, lim);
        }
        let mut next = end;
        while next < lim && matches!(src.at(next), b' ' | b'\t') {
            next += 1;
        }
        if end == start + scheme || next >= lim || (next == end && src.at(end) != b']') {
            return None;
        }
        self.flush(lit, i);
        self.push(Kind::ExternalOpen, i, next, (start, end));
        Some(next)
    }

    fn internal(&mut self, i: usize, lit: usize, lim: usize) -> Option<usize> {
        let src = self.src;
        let start = i + 2;
        let mut j = start;
        let piped = loop {
            if j >= lim {
                return None;
            }
            match src.at(j) {
                b'|' => break true,
                b']' if src.at(j + 1) == b']' && j + 1 < lim => break false,
                b'{' => j = self.template_at(j)?,
                b'\n' | b'[' | b']' | b'<' | b'>' | b'}' => return None,
                _ => j += 1,
            }
        };
        let target = src.trim(start, j);
        if target.0 == target.1 || scheme_len(src, target.0, j) > 0 {
            return None;
        }
        let image = image_name(src, target).is_some();
        // `[[Page|]]` is only expanded when a page is saved; stored text that
        // still has it shows it literally.
        if piped && !image && src.starts_with(j + 1, b"]]") {
            return None;
        }
        self.flush(lit, i);
        if piped {
            let kind = if image {
                Kind::ImageOpen
            } else {
                Kind::LinkOpen
            };
            self.push(kind, i, j + 1, target);
            return Some(j + 1);
        }
        let mut end = j + 2;
        if image {
            self.push(Kind::ImageAtom, i, end, target);
        } else {
            while end < lim && src.at(end).is_ascii_lowercase() {
                end += 1;
            }
            self.push(Kind::LinkAtom, i, end, target);
            self.toks.last_mut().expect("just pushed").close = j;
        }
        Some(end)
    }

    // ── Pass 2: links ───────────────────────────────────────────────────────

    fn match_links(&mut self) {
        struct Frame {
            tok: usize,
            line: usize,
            /// Contains a link, so it cannot be one.
            dead: bool,
        }
        fn kill_links(frames: &mut [Frame], toks: &[Tok]) {
            for f in frames.iter_mut().rev() {
                match toks[f.tok].kind {
                    Kind::RefOpen(_) => break,
                    Kind::LinkOpen => f.dead = true,
                    _ => {}
                }
            }
        }
        // At most MAX_DEPTH frames, so searching the stack is constant time.
        let mut frames: Vec<Frame> = Vec::new();
        let mut line = 0;
        let mut i = 0;
        while i < self.toks.len() {
            match self.toks[i].kind {
                Kind::Newline => line += 1,
                Kind::RefOpen(_) => frames.push(Frame {
                    tok: i,
                    line,
                    dead: false,
                }),
                Kind::LinkOpen | Kind::ImageOpen | Kind::ExternalOpen
                    if frames.len() < MAX_DEPTH =>
                {
                    frames.push(Frame {
                        tok: i,
                        line,
                        dead: false,
                    });
                }
                Kind::RefClose => {
                    let open = self.toks[i].partner;
                    while frames.pop().is_some_and(|f| f.tok != open) {}
                }
                Kind::LinkAtom => kill_links(&mut frames, &self.toks),
                Kind::RBracket => {
                    let mut k = frames.len();
                    while k > 0 {
                        k -= 1;
                        let Frame {
                            tok,
                            line: at,
                            dead,
                        } = frames[k];
                        match self.toks[tok].kind {
                            Kind::RefOpen(_) => break,
                            Kind::ExternalOpen if at == line => {
                                self.pair(tok, i);
                                frames.truncate(k);
                                break;
                            }
                            Kind::ExternalOpen => {
                                frames.remove(k);
                            }
                            kind @ (Kind::LinkOpen | Kind::ImageOpen) => {
                                let double = self.toks.get(i + 1).is_some_and(|t| {
                                    t.kind == Kind::RBracket && t.a == self.toks[i].b
                                });
                                if !double {
                                    break;
                                }
                                frames.truncate(k);
                                if !dead {
                                    self.pair(tok, i);
                                    self.toks[i].b += 1;
                                    self.toks[i + 1].kind = Kind::Skip;
                                    if kind == Kind::ImageOpen {
                                        self.find_caption(tok, i);
                                    } else {
                                        kill_links(&mut frames, &self.toks);
                                    }
                                }
                                i += 1;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// The caption is the last image parameter that is not an option.
    fn find_caption(&mut self, open: usize, close: usize) {
        let mut caption = None;
        let mut first = open + 1;
        let mut i = open + 1;
        loop {
            let at_pipe = i < close && self.toks[i].kind == Kind::Pipe;
            if i >= close || at_pipe {
                let from = self.toks[first - 1].b;
                if !is_image_option(&self.src.text((from, self.toks[i].a))) {
                    caption = Some((first, i));
                }
                if i >= close {
                    break;
                }
                first = i + 1;
            }
            let t = &self.toks[i];
            let matched_open = t.partner != NONE && t.partner > i;
            i = if matched_open { t.partner + 1 } else { i + 1 };
        }
        match caption {
            Some((from, to)) => {
                self.toks[open].caption = from;
                if to != close {
                    self.toks[to].partner = close;
                }
            }
            None => self.toks[open].caption = close,
        }
    }

    /// Links do not nest: turn whatever else looks like a link inside one into
    /// text.
    fn flatten_links(&mut self) {
        let mut links = 0;
        // The count outside the current `<ref>`, whose content is separate.
        let mut outer = 0;
        for i in 0..self.toks.len() {
            let t = self.toks[i];
            let matched = t.partner != NONE;
            match t.kind {
                Kind::RefOpen(_) => outer = std::mem::take(&mut links),
                Kind::RefClose => links = outer,
                Kind::LinkOpen | Kind::ExternalOpen if matched => {
                    if links == 0 {
                        links = 1;
                    } else {
                        self.toks[t.partner].partner = NONE;
                        self.toks[i].partner = NONE;
                        self.toks[i].kind = Kind::LinkText;
                    }
                }
                Kind::RBracket if matched && self.toks[t.partner].kind != Kind::ImageOpen => {
                    links = 0;
                }
                Kind::ExternalOpen | Kind::Bare | Kind::LinkAtom if links > 0 => {
                    self.toks[i].kind = Kind::LinkText;
                }
                _ => {}
            }
        }
    }

    // ── Pass 3: apostrophes ─────────────────────────────────────────────────

    /// Decide what each apostrophe run opens and closes.
    ///
    /// Runs pair up within a line, across tags and external links. The text of
    /// an internal link or image is a line of its own even if it has breaks,
    /// and so is each line of a `<ref>`.
    fn match_quotes(&mut self) -> Vec<Ops> {
        let mut closes = vec![[None; 3]; self.toks.len() + 1];
        let mut quotes: Vec<usize> = Vec::new();
        // The first run of each open context, and whether lines matter in it.
        let mut contexts = vec![(0, true)];
        let mut i = 0;
        while i < self.toks.len() {
            let t = self.toks[i];
            let matched = t.partner != NONE;
            let (from, by_line) = *contexts.last().unwrap_or(&(0, true));
            match t.kind {
                Kind::Quote => quotes.push(i),
                Kind::Newline if by_line => {
                    closes[i] = self.resolve(&quotes[from..], i);
                    quotes.truncate(from);
                }
                Kind::Pipe if matched => {
                    i = t.partner;
                    continue;
                }
                Kind::LinkOpen if matched => contexts.push((quotes.len(), false)),
                Kind::ImageOpen if matched => {
                    contexts.push((quotes.len(), false));
                    i = t.caption;
                    continue;
                }
                Kind::RefOpen(_) => contexts.push((quotes.len(), true)),
                Kind::RefClose | Kind::RBracket
                    if matched && self.toks[t.partner].kind != Kind::ExternalOpen =>
                {
                    contexts.pop();
                    closes[i] = self.resolve(&quotes[from..], i);
                    quotes.truncate(from);
                }
                _ => {}
            }
            i += 1;
        }
        closes[i] = self.resolve(&quotes, i);
        closes
    }

    /// Pair the runs of one line, which ends before token `at`.
    fn resolve(&mut self, quotes: &[usize], at: usize) -> Ops {
        use Op::*;
        #[derive(Clone, Copy, PartialEq)]
        enum State {
            Plain,
            I,
            B,
            /// Italic containing bold, and the reverse.
            Ib,
            Bi,
            /// Opened together by the given run; the first closer decides
            /// which is inside.
            Both(usize),
        }
        self.balance(quotes);
        let two = |a, b| [Some(a), Some(b), None];
        let mut state = State::Plain;
        let mut previous = state;
        for &q in quotes {
            previous = state;
            let n = self.markup_len(q);
            let (ops, next) = match (state, n) {
                (State::Plain, 2) => ([Some(OpenI), None, None], State::I),
                (State::Plain, 3) => ([Some(OpenB), None, None], State::B),
                (State::Plain, _) => (two(OpenI, OpenB), State::Both(q)),
                (State::I, 2) => ([Some(CloseI), None, None], State::Plain),
                (State::I, 3) => ([Some(OpenB), None, None], State::Ib),
                (State::I, _) => (two(CloseI, OpenB), State::B),
                (State::B, 2) => ([Some(OpenI), None, None], State::Bi),
                (State::B, 3) => ([Some(CloseB), None, None], State::Plain),
                (State::B, _) => (two(CloseB, OpenI), State::I),
                (State::Ib, 2) => ([Some(CloseB), Some(CloseI), Some(OpenB)], State::B),
                (State::Ib, 3) => ([Some(CloseB), None, None], State::I),
                (State::Ib, _) => (two(CloseB, CloseI), State::Plain),
                (State::Bi, 2) => ([Some(CloseI), None, None], State::B),
                (State::Bi, 3) => ([Some(CloseI), Some(CloseB), Some(OpenI)], State::I),
                (State::Bi, _) => (two(CloseI, CloseB), State::Plain),
                (State::Both(open), 2) => {
                    self.toks[open].ops = two(OpenB, OpenI);
                    ([Some(CloseI), None, None], State::B)
                }
                (State::Both(_), 3) => ([Some(CloseB), None, None], State::I),
                (State::Both(_), _) => (two(CloseB, CloseI), State::Plain),
            };
            self.toks[q].ops = ops;
            state = next;
        }
        let Some(&last) = quotes.last() else {
            return [None; 3];
        };
        // MediaWiki drops markup that opens with nothing after it. Keep it as
        // text.
        if last + 1 == at {
            let t = &mut self.toks[last];
            let len = t.b - t.a;
            let dangling = match t.ops {
                [Some(OpenI | OpenB), ..] => {
                    t.ops = [None; 3];
                    t.lead = len;
                    state = previous;
                    true
                }
                [Some(CloseI), Some(OpenB), None] => {
                    t.ops[1] = None;
                    t.post = 3;
                    state = State::Plain;
                    true
                }
                [Some(CloseB), Some(OpenI), None] => {
                    t.ops[1] = None;
                    t.post = 2;
                    state = State::Plain;
                    true
                }
                [_, _, Some(_)] => {
                    t.ops[2] = None;
                    state = State::Plain;
                    false
                }
                _ => false,
            };
            if dangling {
                self.warn(last, "apostrophes at the end of a line open nothing");
            }
        }
        let closes = match state {
            State::Plain => return [None; 3],
            State::I => [Some(CloseI), None, None],
            State::B => [Some(CloseB), None, None],
            State::Ib => two(CloseB, CloseI),
            State::Bi => two(CloseI, CloseB),
            State::Both(open) => {
                self.toks[open].ops = two(OpenB, OpenI);
                two(CloseI, CloseB)
            }
        };
        self.warn(
            last,
            "bold or italic is not closed before the end of the line",
        );
        closes
    }

    fn warn(&mut self, tok: usize, message: &str) {
        let t = &self.toks[tok];
        self.diagnostics.push(
            Diagnostic::new(Severity::Warning, message)
                .with_span(Span::new(t.a, t.b))
                .with_code("mediawiki::unclosed"),
        );
    }

    fn markup_len(&self, q: usize) -> usize {
        let t = &self.toks[q];
        t.b - t.a - t.lead
    }

    /// With an odd number of both bold and italic runs, one `'''` was meant as
    /// an apostrophe before `''`. MediaWiki prefers one after a single-letter
    /// word (`l'''amour''`), then one after a longer word, then one after a
    /// space.
    fn balance(&mut self, quotes: &[usize]) {
        let (mut bold, mut italic) = (0, 0);
        for &q in quotes {
            let n = self.markup_len(q);
            bold += usize::from(n != 2);
            italic += usize::from(n != 3);
        }
        if bold % 2 == 0 || italic % 2 == 0 {
            return;
        }
        let (mut single, mut multi, mut space) = (None, None, None);
        for &q in quotes {
            if self.markup_len(q) != 3 {
                continue;
            }
            let p = self.toks[q].a + self.toks[q].lead;
            let back = |n: usize| {
                if p >= self.start + n {
                    self.src.at(p - n)
                } else {
                    self.before[self.start + n - p - 1]
                }
            };
            // Only the current line counts.
            let (one, two) = match back(1) {
                b'\n' => (0, 0),
                c => (c, back(2)),
            };
            if one == b' ' {
                space = space.or(Some(q));
            } else if two == b' ' {
                single = single.or(Some(q));
            } else {
                multi = multi.or(Some(q));
            }
        }
        if let Some(q) = single.or(multi).or(space) {
            self.toks[q].lead += 1;
        }
    }

    // ── Output ──────────────────────────────────────────────────────────────

    /// Move the letters after a link's `]]` from the text that follows into
    /// the link.
    fn take_trail(&mut self, close: usize, from: usize) -> usize {
        let src = self.src;
        let mut end = from;
        // `close + 1` is the second bracket.
        if let Some(t) = self.toks.get_mut(close + 2)
            && t.kind == Kind::Lit
        {
            while end < t.b && src.at(end).is_ascii_lowercase() {
                end += 1;
            }
            t.a = end;
        }
        end
    }

    /// Namespace, target and options of the image opened by token `open`.
    fn image(&self, open: usize) -> (Cow<'a, str>, Cow<'a, str>, Vec<Cow<'a, str>>) {
        let src = self.src;
        let t = &self.toks[open];
        let close = if t.partner == NONE { open } else { t.partner };
        let colon = image_name(src, t.inner).unwrap_or(t.inner.0);
        let (from, to) = src.trim(t.inner.0, colon);
        let mut options = Vec::new();
        let mut first = open + 1;
        let mut i = first;
        while close > open && i <= close {
            if i == close || self.toks[i].kind == Kind::Pipe {
                if first != t.caption {
                    options.push(src.text((self.toks[first - 1].b, self.toks[i].a)));
                }
                first = i + 1;
            }
            // A caption-ending pipe points forward too, but opens nothing.
            let u = &self.toks[i];
            let nested = i < close && u.kind != Kind::Pipe && u.partner != NONE && u.partner > i;
            i = if nested { u.partner + 1 } else { i + 1 };
        }
        let target = decode(src.text(src.trim(colon + 1, t.inner.1)));
        (src.text((from, to)), target, options)
    }
}

/// An open element.
#[derive(Clone, Copy)]
struct Element {
    /// HTML name; empty for images and footnotes, which no tag inside them can
    /// close.
    name: &'static str,
    /// The token that opened it.
    tok: usize,
}

const BARRIER: &str = "";

impl Element {
    /// HTML reopens these after an element around them closed.
    fn is_formatting(self) -> bool {
        matches!(
            self.name,
            "a" | "b"
                | "big"
                | "code"
                | "em"
                | "font"
                | "i"
                | "s"
                | "small"
                | "strike"
                | "strong"
                | "tt"
                | "u"
        )
    }
}

/// Nests the tokens by the rules HTML has for misnested tags: a closing tag
/// closes whatever was opened inside its element, formatting closed that way
/// opens again before the next content, and a closing tag for nothing is
/// ignored.
struct Emitter<'a, 'm, 's, S> {
    t: Tokens<'a, 'm>,
    sink: &'s mut S,
    run: TextRun<'a>,
    stack: Vec<Element>,
    /// Formatting to open again, outermost first.
    reopen: Vec<Element>,
}

impl<'a, S: Sink<'a>> Emitter<'a, '_, '_, S> {
    fn emit(mut self, closes: &[Ops]) {
        let src = self.t.src;
        let mut i = 0;
        loop {
            let pos = self.t.toks.get(i).map_or(self.t.end, |t| t.a);
            for &op in closes[i].iter().flatten() {
                self.quote(op, i, Span::new(pos, pos));
            }
            let Some(&t) = self.t.toks.get(i) else { break };
            let span = Span::new(t.a, t.b);
            let matched = t.partner != NONE;
            match t.kind {
                Kind::Lit => self.lit(t.a, t.b),
                Kind::Char(c) => {
                    self.content(t.a);
                    self.run.char(c, t.a, t.b);
                }
                Kind::LinkText => {
                    self.content(t.a);
                    match decode(src.text((t.a, t.b))) {
                        Cow::Borrowed(_) => self.run.lit(t.a, t.b),
                        Cow::Owned(s) => self.run.str(&s, t.a, t.b),
                    }
                }
                Kind::Skip => {}
                Kind::Quote => {
                    let end = t.b - t.post;
                    let mut p = t.a + t.lead;
                    self.lit(t.a, p);
                    for &op in t.ops.iter().flatten() {
                        let len = match op {
                            Op::OpenI | Op::CloseI => 2,
                            Op::OpenB | Op::CloseB => 3,
                        };
                        let next = (p + len).min(end);
                        self.quote(op, i, Span::new(p, next));
                        p = next;
                    }
                    self.lit(end, t.b);
                }
                Kind::Pipe if matched => {
                    i = t.partner;
                    continue;
                }
                Kind::ExternalOpen if !matched => {
                    let (a, b) = t.inner;
                    let b = trim_url(src, a, b);
                    let scheme = scheme_len(src, a, b);
                    if scheme > 0 && b > a + scheme {
                        self.lit(t.a, a);
                        self.bare(a, b);
                        self.lit(b, t.b);
                    } else {
                        self.lit(t.a, t.b);
                    }
                }
                Kind::Open(name) => {
                    if self.stack.len() + self.reopen.len() < MAX_DEPTH {
                        self.open(Element { name, tok: i }, span);
                    } else {
                        self.lit(t.a, t.b);
                        // The closer of a self-closing tag has no source.
                        if self.t.toks.get(i + 1).is_some_and(|c| c.a == c.b) {
                            i += 1;
                        }
                    }
                }
                Kind::Close(name) => {
                    if !self.close(name, span) {
                        self.warn("closing tag closes nothing", "mediawiki::misnested", span);
                        let content = src.text((t.a, t.b));
                        self.run.flush(self.sink);
                        self.sink.raw_inline(content, span);
                    }
                }
                Kind::RBracket if matched => {
                    if self.t.toks[t.partner].kind == Kind::ImageOpen {
                        self.close_barrier(Container::Image, span);
                    } else {
                        self.close_link(i, t);
                    }
                }
                Kind::RefClose => self.close_barrier(Container::Footnote, span),
                Kind::LinkOpen if matched => self.open(Element { name: "a", tok: i }, span),
                Kind::ExternalOpen => self.open(Element { name: "a", tok: i }, span),
                Kind::RefOpen(_) => self.open_barrier(i, span),
                Kind::ImageOpen if matched => {
                    self.open_barrier(i, span);
                    i = t.caption;
                    continue;
                }
                Kind::Pipe | Kind::RBracket | Kind::LinkOpen | Kind::ImageOpen => {
                    self.lit(t.a, t.b);
                }
                Kind::ImageAtom => {
                    self.open_barrier(i, Span::new(t.a, t.b - 2));
                    self.close_barrier(Container::Image, Span::new(t.b - 2, t.b));
                }
                Kind::Bare => self.bare(t.a, t.b),
                Kind::LinkAtom => {
                    self.content(t.a);
                    self.run.flush(self.sink);
                    let target = decode(src.text(t.inner));
                    let open = Span::new(t.a, t.close);
                    self.sink.start_link(LinkKind::Internal, target, open);
                    let trail = src.text((t.close + 2, t.b));
                    self.sink.end_link(trail, Span::new(t.close, t.b));
                }
                Kind::Newline => {
                    self.content(t.a);
                    self.run.flush(self.sink);
                    self.sink.soft_break(span);
                }
                Kind::Magic => {
                    self.content(t.a);
                    self.run.flush(self.sink);
                    self.sink.magic_word(src.text((t.a, t.b)), span);
                }
                Kind::Br => {
                    self.content(t.a);
                    self.run.flush(self.sink);
                    self.sink.line_break(src.text(t.inner), span);
                }
                Kind::Wbr => {
                    self.content(t.a);
                    self.run.flush(self.sink);
                    self.sink.extension(tag(src, "wbr", t.inner), None, span);
                }
                Kind::Mark(m) => {
                    let mark = self.t.marks[m];
                    if mark.kind != MarkKind::Comment {
                        self.content(t.a);
                    }
                    self.run.flush(self.sink);
                    leaf(src, &mark, self.sink);
                }
            }
            i += 1;
        }
        self.run.flush(self.sink);
        self.close_down_to(0, self.t.end);
    }

    /// Open formatting that is due again, now that there is content for it.
    fn content(&mut self, pos: usize) {
        for e in std::mem::take(&mut self.reopen) {
            self.start(e, Span::new(pos, pos));
        }
    }

    fn lit(&mut self, a: usize, b: usize) {
        if a < b {
            self.content(a);
            self.run.lit(a, b);
        }
    }

    fn bare(&mut self, a: usize, b: usize) {
        self.content(a);
        self.run.flush(self.sink);
        let target = decode(self.t.src.text((a, b)));
        self.sink
            .start_link(LinkKind::Bare, target, Span::new(a, b));
        self.sink.end_link(Cow::Borrowed(""), Span::new(b, b));
    }

    fn quote(&mut self, op: Op, tok: usize, span: Span) {
        match op {
            Op::OpenI => self.open(Element { name: "i", tok }, span),
            Op::OpenB => self.open(Element { name: "b", tok }, span),
            // A tag may have closed it already.
            Op::CloseI | Op::CloseB => {
                let name = if op == Op::CloseI { "i" } else { "b" };
                if !self.close(name, span) {
                    self.warn(
                        "apostrophes close what a tag has already closed",
                        "mediawiki::misnested",
                        span,
                    );
                }
            }
        }
    }

    fn open(&mut self, e: Element, span: Span) {
        self.content(span.start);
        self.start(e, span);
    }

    fn open_barrier(&mut self, tok: usize, span: Span) {
        self.open(Element { name: BARRIER, tok }, span);
    }

    fn start(&mut self, e: Element, span: Span) {
        self.run.flush(self.sink);
        self.stack.push(e);
        let src = self.t.src;
        let t = self.t.toks[e.tok];
        match t.kind {
            Kind::LinkOpen | Kind::ExternalOpen => {
                let kind = if t.kind == Kind::LinkOpen {
                    LinkKind::Internal
                } else {
                    LinkKind::External
                };
                self.sink.start_link(kind, decode(src.text(t.inner)), span);
            }
            Kind::ImageOpen | Kind::ImageAtom => {
                let (namespace, target, options) = self.t.image(e.tok);
                self.sink.start_image(namespace, target, options, span);
            }
            Kind::RefOpen(_) => {
                let (label, attrs) = take_attr(src.text(t.inner), "name");
                self.sink
                    .start_footnote(label.unwrap_or_default(), attrs, span);
            }
            Kind::Open(name) => {
                let tag = tag(src, name, t.inner);
                match name {
                    "b" | "strong" => self.sink.start_bold(Some(tag), span),
                    "i" | "em" => self.sink.start_italic(Some(tag), span),
                    "s" | "strike" | "del" => self.sink.start_strikeout(tag, span),
                    "u" => self.sink.start_underline(tag.attrs, span),
                    "sub" => self.sink.start_subscript(tag.attrs, span),
                    "sup" => self.sink.start_superscript(tag.attrs, span),
                    "code" | "tt" => self.sink.start_code(tag, span),
                    _ => self.sink.start_html(tag, span),
                }
            }
            _ if e.name == "b" => self.sink.start_bold(None, span),
            _ => self.sink.start_italic(None, span),
        }
    }

    fn end(&mut self, e: Element, span: Span) {
        self.run.flush(self.sink);
        let container = match e.name {
            "a" => return self.sink.end_link(Cow::Borrowed(""), span),
            "b" | "strong" => Container::Bold,
            "i" | "em" => Container::Italic,
            "s" | "strike" | "del" => Container::Strikeout,
            "u" => Container::Underline,
            "sub" => Container::Subscript,
            "sup" => Container::Superscript,
            "code" | "tt" => Container::Code,
            BARRIER => match self.t.toks[e.tok].kind {
                Kind::RefOpen(_) => Container::Footnote,
                _ => Container::Image,
            },
            _ => Container::Html,
        };
        self.sink.end(container, span);
    }

    /// Close everything inside the innermost element `name` and take that off
    /// the stack without ending it, or drop it from the formatting to reopen.
    fn unwind(&mut self, name: &str, span: Span) -> Unwound {
        let k = self
            .stack
            .iter()
            .rposition(|e| e.name == BARRIER || e.name == name)
            .filter(|&k| self.stack[k].name == name);
        let Some(k) = k else {
            return match self.reopen.iter().rposition(|e| e.name == name) {
                Some(k) => {
                    self.reopen.remove(k);
                    Unwound::Ended
                }
                None => Unwound::Missing,
            };
        };
        if k + 1 < self.stack.len() {
            self.warn(
                "tags or apostrophes are not nested; they are read as MediaWiki displays them",
                "mediawiki::misnested",
                span,
            );
        }
        while self.stack.len() > k + 1
            && let Some(e) = self.stack.pop()
        {
            self.end(e, Span::new(span.start, span.start));
            if e.is_formatting() {
                self.reopen.insert(0, e);
            }
        }
        self.stack.pop().map_or(Unwound::Missing, Unwound::Open)
    }

    /// Returns false if there is nothing to close.
    fn close(&mut self, name: &str, span: Span) -> bool {
        match self.unwind(name, span) {
            Unwound::Open(e) => self.end(e, span),
            Unwound::Ended => {}
            Unwound::Missing => return false,
        }
        true
    }

    /// Close the link that ends at token `i`.
    fn close_link(&mut self, i: usize, t: Tok) {
        if let Unwound::Open(_) = self.unwind("a", Span::new(t.a, t.b)) {
            let end = if self.t.toks[t.partner].kind == Kind::LinkOpen {
                self.t.take_trail(i, t.b)
            } else {
                t.b
            };
            self.run.flush(self.sink);
            let trail = self.t.src.text((t.b, end));
            self.sink.end_link(trail, Span::new(t.a, end));
        }
    }

    /// Close the innermost image or footnote and all it contains.
    fn close_barrier(&mut self, container: Container, span: Span) {
        let k = self.stack.iter().rposition(|e| e.name == BARRIER);
        let Some(k) = k else { return };
        self.run.flush(self.sink);
        self.close_down_to(k + 1, span.start);
        self.stack.pop();
        self.sink.end(container, span);
    }

    fn close_down_to(&mut self, n: usize, pos: usize) {
        while self.stack.len() > n
            && let Some(e) = self.stack.pop()
        {
            self.end(e, Span::new(pos, pos));
            let t = self.t.toks[e.tok];
            if matches!(t.kind, Kind::Open(_)) {
                self.warn(
                    "tag is not closed",
                    "mediawiki::unclosed",
                    Span::new(t.a, t.b),
                );
            }
        }
        self.reopen.clear();
    }

    fn warn(&mut self, message: &str, code: &'static str, span: Span) {
        self.sink.diagnostic(
            Diagnostic::new(Severity::Warning, message)
                .with_span(span)
                .with_code(code),
        );
    }
}

enum Unwound {
    /// The element is off the stack; its end is yet to be reported.
    Open(Element),
    /// The element had been closed along with one around it.
    Ended,
    Missing,
}

fn tag<'a>(src: Src<'a>, name: &'static str, attrs: (usize, usize)) -> HtmlTag<'a> {
    HtmlTag {
        name: Cow::Borrowed(name),
        attrs: src.text(attrs),
    }
}

/// Report an opaque construct.
fn leaf<'a, S: Sink<'a>>(src: Src<'a>, m: &Mark, sink: &mut S) {
    let content = m.inner.map(|r| src.text(r));
    let attrs = src.text(m.attrs);
    let span = Span::new(m.start, m.end);
    match (m.kind, content) {
        (MarkKind::Comment, content) => sink.inline_comment(content.unwrap_or_default(), span),
        (MarkKind::Template, content) => sink.template(content.unwrap_or_default(), span),
        (MarkKind::Ref, _) => {
            let (label, attrs) = take_attr(attrs, "name");
            sink.footnote_ref(label.unwrap_or_default(), attrs, span);
        }
        (MarkKind::Extension("nowiki"), content) => {
            sink.nowiki(decode(content.unwrap_or_default()), span);
        }
        (MarkKind::Extension("math"), Some(source)) => sink.math_inline(attrs, source, span),
        (MarkKind::Extension(name), content) => {
            let name = Cow::Borrowed(name);
            sink.extension(HtmlTag { name, attrs }, content, span);
        }
        (MarkKind::Dead | MarkKind::BlockOpen(_) | MarkKind::BlockClose(_) | MarkKind::Rule, _) => {
            sink.text(src.text((m.start, m.end)), span)
        }
    }
}

/// Accumulates adjacent text so it is reported as one event, borrowed from the
/// input when it is contiguous there.
struct TextRun<'a> {
    src: Src<'a>,
    span: Option<(usize, usize)>,
    owned: Option<String>,
}

impl<'a> TextRun<'a> {
    fn lit(&mut self, a: usize, b: usize) {
        if a >= b {
            return;
        }
        match self.span {
            None => self.span = Some((a, b)),
            Some((s, e)) if e == a && self.owned.is_none() => self.span = Some((s, b)),
            Some(_) => {
                let text = self.src.text((a, b));
                self.str(&text, a, b);
            }
        }
    }

    fn char(&mut self, c: char, a: usize, b: usize) {
        self.str(c.encode_utf8(&mut [0; 4]), a, b);
    }

    fn str(&mut self, s: &str, a: usize, b: usize) {
        let (start, end) = self.span.unwrap_or((a, a));
        self.owned
            .get_or_insert_with(|| self.src.text((start, end)).into_owned())
            .push_str(s);
        self.span = Some((start, b));
    }

    fn flush<S: Sink<'a>>(&mut self, sink: &mut S) {
        let Some((a, b)) = self.span.take() else {
            return;
        };
        let text = match self.owned.take() {
            Some(s) => Cow::Owned(s),
            None => self.src.text((a, b)),
        };
        sink.text(text, Span::new(a, b));
    }
}
