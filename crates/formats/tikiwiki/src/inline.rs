//! Inline markup: one pass over a range, with a stack of open delimiters.

use std::borrow::Cow;

use rescribe_format_api::Span;

use crate::ast::{MAX_DEPTH, Params};
use crate::scan::{Atom, AtomKind, Window, is_blank};
use crate::sink::{Delimiter, End, Script, Sink};
use crate::syntax;

enum Token<'a> {
    /// Text as written in `start..end`.
    Text(usize, usize),
    /// A character written as an escape.
    Char(char, usize, usize),
    /// Source that stands for nothing: the first `[` of `[[`, `~np~~/np~`.
    Skip(usize, usize),
    /// An opening delimiter; text unless `matched`.
    Open {
        delimiter: Delimiter,
        start: usize,
        end: usize,
        matched: bool,
    },
    Close(Delimiter, usize, usize),
    Other(Other<'a>, usize, usize),
}

enum Other<'a> {
    SoftBreak,
    LineBreak,
    Code(Cow<'a, str>),
    Start(Script),
    StartLink {
        url: Cow<'a, str>,
        relation: Option<Cow<'a, str>>,
    },
    StartWikiLink {
        page: Cow<'a, str>,
        anchor: Option<Cow<'a, str>>,
        relation: Option<&'a str>,
    },
    End(End),
    Image {
        url: String,
        alt: String,
        params: Params,
    },
    Nowiki(&'a str),
    Preformatted {
        wiki: bool,
        content: &'a str,
    },
    Comment {
        html: bool,
        content: &'a str,
    },
    CharRef(char),
    Plugin {
        name: &'a str,
        args: &'a str,
        body: Option<&'a str>,
    },
}

/// The parsed inlines of one range, ready to be emitted.
#[derive(Default)]
pub(crate) struct Inlines<'a> {
    tokens: Vec<Token<'a>>,
}

/// Where a range is, as far as it matters for what is in it.
#[derive(Clone, Copy)]
struct Context {
    /// Links can't contain links.
    links: bool,
    /// `\|` stands for a pipe.
    cell: bool,
    /// The range starts a line, or is parsed by Tiki as if it did.
    line_start: bool,
    /// Number of superscripts and subscripts around it.
    depth: usize,
}

impl<'a> Inlines<'a> {
    /// Parse `start..end`. `atoms` are those found in a range that contains
    /// it.
    pub(crate) fn parse(w: Window<'a>, start: usize, end: usize, atoms: &[Atom]) -> Self {
        Self::with_context(w, start, end, atoms, false)
    }

    /// Like [`Inlines::parse`], for a table cell.
    pub(crate) fn parse_cell(w: Window<'a>, start: usize, end: usize, atoms: &[Atom]) -> Self {
        Self::with_context(w, start, end, atoms, true)
    }

    fn with_context(w: Window<'a>, start: usize, end: usize, atoms: &[Atom], cell: bool) -> Self {
        let context = Context {
            links: true,
            cell,
            line_start: !cell,
            depth: 0,
        };
        let mut inlines = Inlines::default();
        Parser::new(w, (start, end), atoms, &mut inlines.tokens, context).run();
        inlines
    }

    /// Whether there is nothing to emit.
    pub(crate) fn is_empty(&self) -> bool {
        self.tokens.iter().all(|t| matches!(t, Token::Skip(..)))
    }

    /// The text, if there is nothing but text.
    fn into_text(self, w: Window<'a>) -> Option<Cow<'a, str>> {
        let mut run = TextRun::default();
        for token in self.tokens {
            match token {
                Token::Text(start, end) => run.slice(w, start, end),
                Token::Char(ch, start, end) => run.char(w, ch, start, end),
                Token::Skip(start, end) => run.cover(start, end),
                _ => return None,
            }
        }
        Some(run.take(w).map(|(text, _)| text).unwrap_or_default())
    }

    pub(crate) fn emit(self, w: Window<'a>, out: &mut impl Sink<'a>) {
        let mut run = TextRun::default();
        for token in self.tokens {
            match token {
                Token::Text(start, end) => run.slice(w, start, end),
                Token::Char(ch, start, end) => run.char(w, ch, start, end),
                Token::Skip(start, end) => run.cover(start, end),
                Token::Open {
                    start,
                    end,
                    matched: false,
                    ..
                } => run.slice(w, start, end),
                Token::Open {
                    delimiter,
                    start,
                    end,
                    ..
                } => {
                    run.flush(w, out);
                    let span = Span::new(start, end);
                    if delimiter == Delimiter::Color {
                        let (_, foreground, background) =
                            syntax::color_header(w.slice(start + 2, end)).unwrap_or_default();
                        out.start_color(foreground, background, span);
                    } else {
                        out.start_delimited(delimiter, span);
                    }
                }
                Token::Close(delimiter, start, end) => {
                    run.flush(w, out);
                    out.end(End::Delimited(delimiter), Span::new(start, end));
                }
                Token::Other(other, start, end) => {
                    run.flush(w, out);
                    let source = w.slice(start, end);
                    other.emit(source, Span::new(start, end), out);
                }
            }
        }
        run.flush(w, out);
    }
}

impl<'a> Other<'a> {
    fn emit(self, source: &'a str, span: Span, out: &mut impl Sink<'a>) {
        match self {
            Other::SoftBreak => out.soft_break(span),
            Other::LineBreak => out.line_break(span),
            Other::Code(content) => out.inline_code(content, span),
            Other::Start(script) => out.start_script(script, span),
            Other::StartLink { url, relation } => out.start_link(url, relation, span),
            Other::StartWikiLink {
                page,
                anchor,
                relation,
            } => out.start_wiki_link(page, anchor, relation, span),
            Other::End(construct) => out.end(construct, span),
            Other::Image { url, alt, params } => out.image(url, alt, params, span),
            Other::Nowiki(content) => out.nowiki(content, span),
            Other::Preformatted { wiki, content } => out.inline_preformatted(wiki, content, span),
            Other::Comment { html, content } => out.comment(html, content, span),
            Other::CharRef(ch) => out.char_ref(source, ch, span),
            Other::Plugin { name, args, body } => out.plugin(name, args, body, span),
        }
    }
}

/// Joins adjacent text tokens, borrowing as long as they are contiguous.
#[derive(Default)]
struct TextRun {
    span: Option<(usize, usize)>,
    /// The part not copied to `owned` yet.
    slice: Option<(usize, usize)>,
    owned: String,
}

impl TextRun {
    fn cover(&mut self, start: usize, end: usize) {
        self.span = Some((self.span.map_or(start, |s| s.0), end));
    }

    fn own(&mut self, w: Window<'_>) {
        if let Some((start, end)) = self.slice.take() {
            self.owned.push_str(w.slice(start, end));
        }
    }

    fn slice(&mut self, w: Window<'_>, start: usize, end: usize) {
        self.cover(start, end);
        match &mut self.slice {
            Some(s) if s.1 == start => s.1 = end,
            _ => {
                self.own(w);
                self.slice = Some((start, end));
            }
        }
    }

    fn char(&mut self, w: Window<'_>, ch: char, start: usize, end: usize) {
        self.cover(start, end);
        self.own(w);
        self.owned.push(ch);
    }

    /// The text so far, unless there is none.
    fn take<'a>(&mut self, w: Window<'a>) -> Option<(Cow<'a, str>, Span)> {
        let (start, end) = self.span.take()?;
        let text = if self.owned.is_empty() {
            let (s, e) = self.slice.take()?;
            Cow::Borrowed(w.slice(s, e))
        } else {
            self.own(w);
            Cow::Owned(std::mem::take(&mut self.owned))
        };
        (!text.is_empty()).then_some((text, Span::new(start, end)))
    }

    fn flush<'a>(&mut self, w: Window<'a>, out: &mut impl Sink<'a>) {
        if let Some((text, span)) = self.take(w) {
            out.text(text, span);
        }
    }
}

/// Finds the next occurrence of a needle outside of atoms, remembering the
/// last answer so that asking at increasing positions is linear.
struct Finder<'s> {
    needle: &'static str,
    /// Those that may still be in the way.
    atoms: &'s [Atom],
    found: Option<usize>,
    asked: bool,
}

impl<'s> Finder<'s> {
    fn new(needle: &'static str, atoms: &'s [Atom]) -> Self {
        Finder {
            needle,
            atoms,
            found: None,
            asked: false,
        }
    }

    fn next(&mut self, w: Window<'_>, from: usize, end: usize) -> Option<usize> {
        let stale = match self.found {
            Some(p) => p < from,
            None => !self.asked,
        };
        if stale {
            self.asked = true;
            self.found = self.search(w, from, end);
        }
        self.found
    }

    fn search(&mut self, w: Window<'_>, mut from: usize, end: usize) -> Option<usize> {
        while from <= end {
            let p = w.find(self.needle, from, end)?;
            let passed = self.atoms.iter().take_while(|a| a.end <= p).count();
            self.atoms = &self.atoms[passed..];
            match self.atoms.first() {
                Some(atom) if atom.start <= p => from = atom.end,
                _ => return Some(p),
            }
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorRole {
    Open,
    Close,
    Text,
}

struct Parser<'a, 't, 's> {
    w: Window<'a>,
    context: Context,
    start: usize,
    at: usize,
    end: usize,
    text_start: usize,
    atoms: &'s [Atom],
    tokens: &'t mut Vec<Token<'a>>,
    /// Token indices of the open delimiters, innermost last.
    stack: Vec<(Delimiter, usize)>,
    /// Where the innermost of each delimiter is on the stack.
    open: [Option<usize>; Delimiter::COUNT],
    /// What each `~~` is, by position. Set when the first one is met.
    colors: Option<Vec<(usize, ColorRole)>>,
    saw_newline: bool,
    code_end: Finder<'s>,
    code_newline: Finder<'s>,
    newline: Finder<'s>,
    pipe: Finder<'s>,
    link_end: Finder<'s>,
    wiki_end: Finder<'s>,
    wiki_start: Finder<'s>,
}

impl<'a, 't, 's> Parser<'a, 't, 's> {
    fn new(
        w: Window<'a>,
        (start, end): (usize, usize),
        atoms: &'s [Atom],
        tokens: &'t mut Vec<Token<'a>>,
        context: Context,
    ) -> Self {
        let atoms = &atoms[atoms.partition_point(|a| a.start < start)..];
        Parser {
            w,
            context,
            start,
            at: start,
            end,
            text_start: start,
            atoms,
            tokens,
            stack: Vec::new(),
            open: [None; Delimiter::COUNT],
            colors: None,
            saw_newline: false,
            code_end: Finder::new("+-", &[]),
            code_newline: Finder::new("\n", &[]),
            newline: Finder::new("\n", atoms),
            pipe: Finder::new("|", atoms),
            link_end: Finder::new("]", atoms),
            wiki_end: Finder::new("))", atoms),
            wiki_start: Finder::new("((", atoms),
        }
    }

    fn run(&mut self) {
        while self.at < self.end {
            let rest = self.w.slice(self.at, self.end);
            let special = |b: &u8| {
                matches!(
                    b,
                    b'_' | b'\''
                        | b'='
                        | b'-'
                        | b':'
                        | b'^'
                        | b'~'
                        | b'{'
                        | b'['
                        | b'('
                        | b'%'
                        | b'&'
                        | b'\\'
                        | b'\n'
                )
            };
            let Some(p) = rest.as_bytes().iter().position(special) else {
                break;
            };
            self.at += p;
            let rest = &rest[p..];
            if !self.construct(rest) {
                self.at += 1;
            }
        }
        self.at = self.end;
        self.flush_text(self.end);
    }

    /// Try to read a construct at the start of `rest`; `false` leaves the
    /// character as text.
    fn construct(&mut self, rest: &'a str) -> bool {
        let bytes = rest.as_bytes();
        match bytes[0] {
            b'\n' => {
                self.soft_break(rest);
                true
            }
            b'{' => self.atom(),
            b'~' => self.atom() || self.char_ref(rest) || self.color(rest),
            b'&' => self.char_ref(rest),
            b'_' => rest.starts_with("__") && self.delimiter(Delimiter::Bold, true),
            b'\'' => rest.starts_with("''") && self.delimiter(Delimiter::Italic, true),
            b'=' => rest.starts_with("===") && self.delimiter(Delimiter::Underline, true),
            b':' => rest.starts_with("::") && self.delimiter(Delimiter::Center, true),
            b'^' => self.delimiter(Delimiter::Box, true),
            b'%' => {
                let found = rest.starts_with("%%%");
                if found {
                    self.other(Other::LineBreak, 3);
                }
                found
            }
            b'-' if rest.starts_with("--") => self.dashes(rest),
            b'-' => rest.starts_with("-+") && self.code(),
            b'[' => self.link(rest),
            b'(' => self.context.links && self.wiki_link(rest),
            b'\\' => self.context.cell && self.backslashes(rest),
            _ => false,
        }
    }

    fn flush_text(&mut self, end: usize) {
        if self.text_start < end {
            self.tokens.push(Token::Text(self.text_start, end));
        }
    }

    /// Record a token for the next `len` bytes and move past them.
    fn token(&mut self, len: usize, token: Token<'a>) {
        self.flush_text(self.at);
        self.tokens.push(token);
        self.at += len;
        self.text_start = self.at;
    }

    fn other(&mut self, other: Other<'a>, len: usize) {
        self.token(len, Token::Other(other, self.at, self.at + len));
    }

    /// A line break; blanks around it are not significant.
    fn soft_break(&mut self, rest: &str) {
        let before = self.w.slice(self.text_start, self.at);
        self.flush_text(self.text_start + before.trim_end_matches([' ', '\t', '\r']).len());
        self.tokens
            .push(Token::Other(Other::SoftBreak, self.at, self.at + 1));
        self.at += rest.len() - rest.trim_start_matches(is_blank).len();
        self.text_start = self.at;
        self.end_line();
    }

    /// Forget the open delimiters that cannot span lines.
    fn end_line(&mut self) {
        self.saw_newline = true;
        self.stack.retain(|(d, _)| d.spans_lines());
        self.index_open();
    }

    fn index_open(&mut self) {
        self.open = [None; Delimiter::COUNT];
        for (i, (d, _)) in self.stack.iter().enumerate() {
            self.open[*d as usize] = Some(i);
        }
    }

    fn delimiter(&mut self, delimiter: Delimiter, can_open: bool) -> bool {
        let len = delimiter.marker().len();
        let Some(index) = self.open[delimiter as usize] else {
            if can_open {
                self.open_delimiter(delimiter, len);
            }
            return can_open;
        };
        self.flush_text(self.at);
        self.text_start = self.at;
        let opener = self.stack[index].1;
        self.stack.truncate(index);
        self.index_open();
        let empty = self.tokens[opener + 1..]
            .iter()
            .all(|t| matches!(t, Token::Skip(..)));
        if empty {
            // Nothing in between: Tiki would show nothing, so keep the
            // delimiters readable instead.
            self.at += len;
            return true;
        }
        if let Token::Open { matched, .. } = &mut self.tokens[opener] {
            *matched = true;
        }
        self.token(len, Token::Close(delimiter, self.at, self.at + len));
        true
    }

    fn open_delimiter(&mut self, delimiter: Delimiter, len: usize) {
        self.flush_text(self.at);
        self.text_start = self.at;
        self.open[delimiter as usize] = Some(self.stack.len());
        self.stack.push((delimiter, self.tokens.len()));
        self.token(
            len,
            Token::Open {
                delimiter,
                start: self.at,
                end: self.at + len,
                matched: false,
            },
        );
    }

    fn dashes(&mut self, rest: &'a str) -> bool {
        let after = &rest[2..];
        let before = self.w.slice(self.start, self.at);
        let can_open = !after.is_empty()
            && !after.starts_with([' ', '\t', '\r', '\n', '>', '-'])
            && !before.ends_with("<!")
            && !before.ends_with("//");
        if !self.delimiter(Delimiter::Strikethrough, can_open) {
            // Not strikethrough: a run of dashes is text as a whole.
            self.at += rest.len() - rest.trim_start_matches('-').len();
        }
        true
    }

    /// `-+code+-`, which Tiki only recognizes after a blank or at the start
    /// of a line.
    fn code(&mut self) -> bool {
        let before = self.w.slice(self.w.base, self.at);
        let line_start = self.at == self.start && self.context.line_start;
        if !line_start && !before.ends_with(is_blank) {
            return false;
        }
        let from = self.at + 2;
        let Some(close) = self.code_end.next(self.w, from, self.end) else {
            return false;
        };
        let newline = self.code_newline.next(self.w, from, self.end);
        if newline.is_some_and(|n| n < close) {
            return false;
        }
        let content = syntax::unescape(self.w.slice(from, close));
        self.other(Other::Code(content), close + 2 - self.at);
        true
    }

    /// Before a pipe, an odd number of backslashes makes it text, and every
    /// two stand for one.
    fn backslashes(&mut self, rest: &'a str) -> bool {
        let run = rest.len() - rest.trim_start_matches('\\').len();
        let escapes = rest[run..].starts_with('|');
        let after = self.w.text[self.at + run - self.w.base..].as_bytes();
        let before_delimiter =
            run == rest.len() && after.first() == Some(&b'|') && after.get(1) != Some(&b'|');
        if escapes || before_delimiter {
            let kept = self.at + run / 2;
            self.flush_text(kept);
            self.tokens.push(Token::Skip(kept, self.at + run));
            self.text_start = self.at + run;
        }
        self.at += run + escapes as usize;
        true
    }

    fn char_ref(&mut self, rest: &'a str) -> bool {
        if let Some((len, ch)) = syntax::escape(rest) {
            self.token(len, Token::Char(ch, self.at, self.at + len));
            return true;
        }
        let Some((len, ch)) = syntax::char_ref(rest) else {
            return false;
        };
        self.other(Other::CharRef(ch), len);
        true
    }

    fn color(&mut self, rest: &'a str) -> bool {
        if !rest.starts_with("~~") {
            return false;
        }
        if self.colors.is_none() {
            self.colors = Some(self.pair_colors());
        }
        let colors = self.colors.as_deref().unwrap_or_default();
        let role = colors
            .binary_search_by_key(&self.at, |c| c.0)
            .map_or(ColorRole::Text, |i| colors[i].1);
        match (role, syntax::color_header(&rest[2..])) {
            (ColorRole::Open, Some((len, ..))) => {
                self.open_delimiter(Delimiter::Color, 2 + len);
            }
            (ColorRole::Close, _) if self.open[Delimiter::Color as usize].is_some() => {
                self.delimiter(Delimiter::Color, false);
            }
            // Skipped as a whole, like the scan for atoms does.
            _ => self.at += 2,
        }
        true
    }

    /// Tell openers from closers in the rest of the range. Colored text can
    /// contain colored text, and a closer can look like an opener: in
    /// `~~red:a~~ b: c`. As Tiki colors the innermost first, `~~red:` opens,
    /// and closes the one before only if nothing closes it.
    fn pair_colors(&self) -> Vec<(usize, ColorRole)> {
        let mut colors: Vec<(usize, ColorRole)> = Vec::new();
        // Indices of openers without a closer so far.
        let mut open: Vec<usize> = Vec::new();
        let mut atoms = self.atoms;
        let mut at = self.at;
        while let Some(p) = self.w.find("~", at, self.end) {
            at = p;
            let passed = atoms.iter().take_while(|a| a.end <= at).count();
            atoms = &atoms[passed..];
            if let Some(atom) = atoms.first()
                && atom.start <= at
            {
                at = atom.end;
                if at > self.end {
                    break;
                }
                continue;
            }
            let rest = self.w.slice(at, self.end);
            if syntax::char_ref(rest).is_some() || !rest.starts_with("~~") {
                at += syntax::tilde_len(rest);
                continue;
            }
            let mut role = ColorRole::Text;
            at += 2;
            if let Some((len, ..)) = syntax::color_header(&rest[2..]) {
                if open.len() < MAX_DEPTH {
                    open.push(colors.len());
                    role = ColorRole::Open;
                }
                at += len;
            } else if open.pop().is_some() {
                role = ColorRole::Close;
            }
            colors.push((p, role));
        }
        while let Some(closer) = open.pop() {
            colors[closer].1 = if open.pop().is_some() {
                ColorRole::Close
            } else {
                ColorRole::Text
            };
        }
        colors
    }

    fn atom(&mut self) -> bool {
        // Those starting earlier were inside something already consumed.
        let skip = self.atoms.iter().take_while(|a| a.start < self.at).count();
        self.atoms = &self.atoms[skip..];
        let Some(&atom) = self.atoms.first() else {
            return false;
        };
        if atom.start != self.at || atom.end > self.end {
            return false;
        }
        let len = atom.end - atom.start;
        let body = self.w.slice(atom.body.0, atom.body.1);
        let other = match atom.kind {
            AtomKind::Verbatim(0) if body.is_empty() => {
                self.token(len, Token::Skip(atom.start, atom.end));
                return true;
            }
            AtomKind::Verbatim(0) => Other::Nowiki(body),
            AtomKind::Verbatim(i @ (1 | 2)) => Other::Preformatted {
                wiki: i == 2,
                content: body,
            },
            AtomKind::Verbatim(i) => Other::Comment {
                html: i == 4,
                content: body,
            },
            AtomKind::Plugin { has_body } => {
                let name = self.w.slice(atom.name.0, atom.name.1);
                let args = self.w.slice(atom.args.0, atom.args.1);
                let plain = has_body && self.w.is_blank(atom.args.0, atom.args.1);
                let script = match name {
                    "SUP" => Some(Script::Super),
                    "SUB" => Some(Script::Sub),
                    _ => None,
                };
                if let Some(script) = script.filter(|_| plain && self.context.depth < MAX_DEPTH) {
                    let context = Context {
                        cell: false,
                        line_start: true,
                        depth: self.context.depth + 1,
                        ..self.context
                    };
                    self.nested(
                        (Other::Start(script), atom.start, atom.body.0),
                        (End::Script(script), atom.body.1, atom.end),
                        atom.body,
                        context,
                    );
                    return true;
                }
                let interpreted = match name {
                    "MONO" if plain => self.monospace(&atom),
                    "img" => image(args),
                    _ => None,
                };
                interpreted.unwrap_or(Other::Plugin {
                    name,
                    args,
                    body: has_body.then_some(body),
                })
            }
        };
        self.other(other, len);
        true
    }

    /// `{MONO()}text{MONO}` with nothing but text in it is the same as
    /// `-+text+-`, and can be used where that can't.
    fn monospace(&self, atom: &Atom) -> Option<Other<'a>> {
        let inner = &self.atoms[1..];
        let inner = &inner[..inner.partition_point(|a| a.start < atom.end)];
        if inner
            .iter()
            .any(|a| a.body.0 < a.body.1 || a.args.0 < a.args.1)
        {
            return None;
        }
        let context = Context {
            line_start: false,
            cell: false,
            ..self.context
        };
        let mut inlines = Inlines::default();
        Parser::new(self.w, atom.body, inner, &mut inlines.tokens, context).run();
        inlines.into_text(self.w).map(Other::Code)
    }

    /// A construct with a range of its own.
    fn nested(
        &mut self,
        start: (Other<'a>, usize, usize),
        end: (End, usize, usize),
        range: (usize, usize),
        context: Context,
    ) {
        self.flush_text(self.at);
        self.tokens.push(Token::Other(start.0, start.1, start.2));
        let mut inner = Parser::new(self.w, range, self.atoms, self.tokens, context);
        inner.run();
        let saw_newline = inner.saw_newline;
        self.at = end.2;
        self.text_start = self.at;
        self.tokens
            .push(Token::Other(Other::End(end.0), end.1, end.2));
        if saw_newline {
            self.end_line();
        }
    }

    fn label_context(&self) -> Context {
        Context {
            links: false,
            cell: false,
            line_start: false,
            ..self.context
        }
    }

    /// `[url]`, `[url|label]`, `[url|label|relation]`, or `[[` for a literal
    /// bracket.
    fn link(&mut self, rest: &'a str) -> bool {
        let run = rest.len() - rest.trim_start_matches('[').len();
        if run > 1 {
            self.token(1, Token::Skip(self.at, self.at + 1));
            self.at += run - 1;
            return true;
        }
        if !self.context.links {
            return false;
        }
        let w = self.w;
        let start = self.at + 1;
        let Some(close) = self.link_end.next(w, start, self.end) else {
            return false;
        };
        let pipe = self.pipe.next(w, start, self.end);
        let url_end = pipe.map_or(close, |p| p.min(close));
        let newline = self.newline.next(w, start, self.end);
        // Tiki only takes brackets around two or more characters as a link.
        if close - start < 2 || newline.is_some_and(|n| n < url_end) || w.is_blank(start, url_end) {
            return false;
        }
        let mut label = (url_end, url_end);
        let mut relation = None;
        if url_end < close {
            let pipe = self.pipe.next(w, url_end + 1, self.end);
            label = (url_end + 1, pipe.map_or(close, |p| p.min(close)));
            if label.1 < close {
                relation = Some(syntax::unescape(w.slice(label.1 + 1, close)));
            }
        }
        let start_link = Other::StartLink {
            url: syntax::unescape(w.slice(start, url_end).trim()),
            relation,
        };
        self.nested(
            (start_link, self.at, label.0),
            (End::Link, label.1, close + 1),
            label,
            self.label_context(),
        );
        true
    }

    /// `((page))`, `((page|label))`, `((page|#anchor|label))`, each also as
    /// `(relation(...))`.
    fn wiki_link(&mut self, rest: &'a str) -> bool {
        let w = self.w;
        let Some(relation_len) = syntax::wiki_link_opener(rest) else {
            return false;
        };
        let relation = (relation_len > 0).then(|| &rest[1..=relation_len]);
        let start = self.at + relation_len + 2;
        let Some(close) = self.wiki_end.next(w, start, self.end) else {
            return false;
        };
        let newline = self.newline.next(w, start, self.end);
        let another = self.wiki_start.next(w, start, self.end);
        // Checked before looking at the content, which can be long.
        if newline.is_some_and(|n| n < close) || another.is_some_and(|n| n < close) {
            return false;
        }
        let content = w.slice(start, close);
        let page_len = content.find('|').unwrap_or(content.len());
        let page = content[..page_len].trim();
        if page.is_empty() || page.starts_with(['(', ')']) {
            return false;
        }
        let mut label = (start + page_len + 1).min(close);
        let mut anchor = None;
        if let Some(after) = w.slice(label, close).strip_prefix('#') {
            let len = after.find('|').unwrap_or(after.len());
            anchor = Some(syntax::unescape(&after[..len]));
            label = (label + 1 + len + 1).min(close);
        }
        let start_link = Other::StartWikiLink {
            page: syntax::unescape(page),
            anchor,
            relation,
        };
        self.nested(
            (start_link, self.at, label),
            (End::WikiLink, close, close + 2),
            (label, close),
            self.label_context(),
        );
        true
    }
}

/// `{img name=value ...}`, whose arguments may also be in parentheses. `None`
/// when they are not `name=value` pairs.
fn image<'a>(args: &str) -> Option<Other<'a>> {
    let args = args
        .strip_prefix('(')
        .and_then(|a| a.strip_suffix(')'))
        .unwrap_or(args);
    if args.trim().is_empty() {
        return None;
    }
    let mut url = String::new();
    let mut alt = String::new();
    let mut params = Vec::new();
    for (name, value) in syntax::parse_params(args) {
        match name.as_str() {
            "" => return None,
            "src" if url.is_empty() => url = value,
            "alt" if alt.is_empty() => alt = value,
            _ => params.push((name, value)),
        }
    }
    Some(Other::Image { url, alt, params })
}
