//! Streaming writer.
//!
//! Output goes to the sink as each piece of text (paragraph, heading, list item, table cell,
//! definition term or description) and each other block completes, so memory is bounded by the
//! largest piece of text plus the nesting depth. How text is spelled is decided in
//! [`crate::render`].

use std::io::Write;

use crate::ast::{CellAlign, ListStyle};
use crate::block::MAX_JOINED;
use crate::events::{Event, OwnedEvent};
use crate::render::{Env, Place, State, raw_content, render, tag_attrs};
use crate::sink::HeadingFormat;

enum Container {
    List(ListStyle),
    Definitions,
    Item,
    Quote,
    Table,
    Row {
        empty: bool,
    },
    /// A multi-line cell.
    Cell {
        colspan: u32,
    },
}

#[derive(Clone, Copy)]
struct CellStart {
    is_header: bool,
    align: CellAlign,
    colspan: u32,
    continues_above: bool,
}

/// The piece of text being collected.
enum Unit {
    Paragraph,
    Heading(HeadingFormat),
    Item {
        style: ListStyle,
        number: Option<u32>,
        icon: Option<String>,
    },
    Term {
        legacy: bool,
    },
    Description,
    Cell(CellStart),
}

/// Streaming TWiki writer. I/O errors are ignored; use a sink that records them if they
/// matter.
pub struct Writer<W: Write> {
    sink: W,
    out: String,
    containers: Vec<Container>,
    unit: Option<(Unit, Vec<OwnedEvent>)>,
    legacy_term: bool,
    state: State,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Writer {
            sink,
            out: String::new(),
            containers: Vec::new(),
            unit: None,
            legacy_term: false,
            state: State::default(),
        }
    }

    /// Write whatever is unfinished and return the sink.
    pub fn finish(mut self) -> W {
        self.end_unit();
        self.flush();
        self.sink
    }

    fn flush(&mut self) {
        let _ = self.sink.write_all(self.out.as_bytes());
        for open in [&mut self.state.macro_open, &mut self.state.cell_open] {
            // The parser gives up on them after `MAX_JOINED`, rounded up to a line.
            *open = open
                .map(|n| n + self.out.len())
                .filter(|&n| n <= 2 * MAX_JOINED);
        }
        self.out.clear();
    }

    /// Number of lists open in the innermost quote or multi-line cell.
    fn list_depth(&self) -> usize {
        self.containers
            .iter()
            .rev()
            .take_while(|c| !matches!(c, Container::Quote | Container::Cell { .. }))
            .filter(|c| matches!(c, Container::List(_) | Container::Definitions))
            .count()
    }

    fn push_indent(&mut self) {
        self.out.push_str(&"   ".repeat(self.list_depth()));
    }

    /// Finish the text before a block. The first block in a cell makes it a multi-line cell.
    fn begin_block(&mut self) {
        let Some((Unit::Cell(cell), events)) =
            self.unit.take_if(|(unit, _)| matches!(unit, Unit::Cell(_)))
        else {
            self.end_unit();
            return;
        };
        self.out.push_str(">>\n");
        self.containers.push(Container::Cell {
            colspan: cell.colspan,
        });
        if !events.is_empty() {
            self.unit = Some((Unit::Paragraph, events));
            self.end_unit();
        }
    }

    /// End a block, in a list with a line end only: a blank line would end the list.
    fn end_block(&mut self) {
        self.out.push('\n');
        if self.list_depth() == 0 {
            self.out.push('\n');
        }
        self.end_line();
    }

    fn end_line(&mut self) {
        self.state.tag_open = false;
        self.flush();
    }

    /// End a list or table, whose last line is already complete.
    fn end_lines(&mut self) {
        if self.list_depth() == 0 {
            self.out.push('\n');
        }
        self.end_line();
    }

    fn start_text(&mut self, unit: Unit) {
        self.unit = Some((unit, Vec::new()));
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartParagraph => {
                self.begin_block();
                self.start_text(Unit::Paragraph);
            }
            Event::StartHeading {
                level,
                no_toc,
                html,
            } => {
                self.begin_block();
                self.start_text(Unit::Heading(HeadingFormat {
                    level: level.clamp(1, 6),
                    no_toc,
                    html,
                }));
            }
            Event::EndParagraph
            | Event::EndHeading
            | Event::EndDefinitionTerm
            | Event::EndDefinitionDesc => self.end_unit(),
            Event::StartList { style } => {
                self.begin_block();
                self.containers.push(Container::List(style));
            }
            Event::StartDefinitionList => {
                self.begin_block();
                self.containers.push(Container::Definitions);
            }
            Event::EndList | Event::EndDefinitionList => {
                self.end_unit();
                self.containers.pop();
                self.end_lines();
            }
            Event::StartListItem { number, icon } => {
                self.end_unit();
                let style = match self.containers.last() {
                    Some(Container::List(style)) => *style,
                    _ => ListStyle::Bullet,
                };
                self.containers.push(Container::Item);
                self.start_text(Unit::Item {
                    style,
                    number,
                    icon: icon.map(|s| s.into_owned()),
                });
            }
            Event::StartDefinitionItem { legacy } => {
                self.end_unit();
                self.containers.push(Container::Item);
                self.legacy_term = legacy;
            }
            Event::EndListItem | Event::EndDefinitionItem => {
                self.end_unit();
                self.containers.pop();
            }
            Event::StartDefinitionTerm => {
                self.end_unit();
                self.start_text(Unit::Term {
                    legacy: self.legacy_term,
                });
            }
            Event::StartDefinitionDesc => {
                self.end_unit();
                self.start_text(Unit::Description);
            }
            Event::StartTable => {
                self.begin_block();
                self.containers.push(Container::Table);
            }
            Event::EndTable => {
                self.containers.pop();
                self.end_lines();
            }
            Event::StartTableRow => {
                self.push_indent();
                self.out.push('|');
                self.containers.push(Container::Row { empty: true });
            }
            Event::EndTableRow => {
                if let Some(Container::Row { empty: true }) = self.containers.pop() {
                    self.out.push_str("  |");
                }
                self.out.push('\n');
                self.end_line();
            }
            Event::StartTableCell {
                is_header,
                align,
                colspan,
                continues_above,
            } => {
                if let Some(Container::Row { empty }) = self.containers.last_mut() {
                    *empty = false;
                }
                self.start_text(Unit::Cell(CellStart {
                    is_header,
                    align,
                    colspan: colspan.max(1),
                    continues_above,
                }));
            }
            Event::EndTableCell => {
                self.end_unit();
                if let Some(&Container::Cell { colspan }) = self.containers.last() {
                    self.containers.pop();
                    self.out.push_str("<<");
                    self.out.push_str(&"|".repeat(colspan as usize));
                }
            }
            Event::StartBlockquote { attrs } => {
                self.begin_block();
                self.push_indent();
                self.out
                    .push_str(&format!("<blockquote{}>\n", tag_attrs(&attrs)));
                self.containers.push(Container::Quote);
                self.end_line();
            }
            Event::EndBlockquote => {
                self.end_unit();
                self.containers.pop();
                self.push_indent();
                self.out.push_str("</blockquote>");
                self.end_block();
            }
            Event::CodeBlock {
                content,
                tag,
                attrs,
            } => {
                let (name, content) = raw_content(&content, tag);
                self.raw_block(name, &attrs, &content);
            }
            Event::Literal { content, attrs } => {
                let content = if content.to_ascii_lowercase().contains("</literal") {
                    content.replace("</", "&lt;/")
                } else {
                    content.into_owned()
                };
                self.raw_block("literal", &attrs, &content);
            }
            Event::Comment { content } => {
                let content = content.replace("-->", "--&gt;");
                self.line_block(&format!("<!--{content}-->"));
            }
            Event::HorizontalRule { html } => {
                // Dashes only make a rule in the first column.
                let html = html || self.list_depth() > 0;
                self.line_block(if html { "<hr />" } else { "---" });
            }
            Event::RawBlock { content } => self.line_block(&content),
            inline => {
                let (_, events) = self
                    .unit
                    .get_or_insert_with(|| (Unit::Paragraph, Vec::new()));
                match (inline, events.last_mut()) {
                    (Event::Text(text), _) if text.is_empty() => {}
                    (Event::Text(text), Some(Event::Text(previous))) => {
                        previous.to_mut().push_str(&text);
                    }
                    (inline, _) => events.push(inline.into_owned()),
                }
            }
        }
    }

    fn line_block(&mut self, text: &str) {
        self.begin_block();
        self.push_indent();
        self.out.push_str(text);
        self.end_block();
    }

    fn raw_block(&mut self, tag: &str, attrs: &str, content: &str) {
        let attrs = tag_attrs(attrs);
        self.line_block(&format!("<{tag}{attrs}>\n{content}\n</{tag}>"));
    }

    fn end_unit(&mut self) {
        let Some((unit, events)) = self.unit.take() else {
            return;
        };
        let indent = "   ".repeat(self.list_depth());
        // Two more spaces keep a line of an item from starting an item of its own.
        let line_end = match unit {
            Unit::Paragraph if indent.is_empty() => "\n".to_string(),
            Unit::Paragraph | Unit::Item { .. } | Unit::Description => format!("\n{indent}  "),
            Unit::Heading { .. } | Unit::Term { .. } | Unit::Cell { .. } => " ".to_string(),
        };
        let env = Env {
            place: match &unit {
                Unit::Paragraph => Place::Paragraph {
                    column_zero: indent.is_empty(),
                },
                Unit::Heading { .. } => Place::Heading,
                Unit::Item { icon: None, .. } => Place::Item,
                Unit::Item { .. } | Unit::Description => Place::Description,
                Unit::Term { .. } => Place::Term,
                Unit::Cell(cell) => Place::Cell {
                    is_header: cell.is_header,
                },
            },
            line_end: &line_end,
            in_block_cell: self
                .containers
                .iter()
                .any(|c| matches!(c, Container::Cell { .. })),
        };
        let body = render(&events, env, &mut self.state);

        match unit {
            // In a list, an empty line would end it.
            Unit::Paragraph if body.trim().is_empty() => {}
            Unit::Paragraph => {
                if !indent.is_empty() {
                    self.out.push_str(&line_end[1..]);
                }
                self.out.push_str(&body);
                self.end_block();
            }
            Unit::Heading(format) => {
                let level = format.level;
                // `---+` only makes a heading in the first column.
                if format.html || !indent.is_empty() {
                    let no_toc = if format.no_toc { "!!" } else { "" };
                    self.out
                        .push_str(&format!("{indent}<h{level}>{no_toc}{body}</h{level}>"));
                    self.end_block();
                } else {
                    let pluses = "+".repeat(level.into());
                    let no_toc = if format.no_toc { "!!" } else { "" };
                    self.out.push_str(&format!("---{pluses}{no_toc} {body}\n"));
                    self.end_line();
                }
            }
            Unit::Item {
                style,
                number,
                icon,
            } => {
                self.out.push_str(&indent);
                self.out.push_str(&marker(style, number));
                if let Some(icon) = icon {
                    self.out.push_str(&format!(" icon:{icon}"));
                }
                self.out.push_str(&format!(" {body}\n"));
                self.end_line();
            }
            Unit::Description => {
                self.out.push_str(&body);
                self.out.push('\n');
                self.end_line();
            }
            Unit::Term { legacy } => {
                let legacy = legacy
                    && !body.is_empty()
                    && !body.starts_with('$')
                    && !body.contains([' ', '\t', '\n', '<', '{']);
                let dollar = if legacy { "" } else { "$ " };
                // A term can't be empty.
                let body = if body.is_empty() { "<nop>" } else { &body };
                self.out.push_str(&format!("{indent}{dollar}{body}: "));
                self.flush();
            }
            Unit::Cell(cell) => {
                let bars = "|".repeat(cell.colspan as usize);
                if cell.continues_above {
                    self.out.push_str(&format!("^{bars}"));
                } else {
                    let star = if cell.is_header { "*" } else { "" };
                    let (left, right) = match cell.align {
                        CellAlign::Default => (" ", " "),
                        CellAlign::Center => ("  ", "  "),
                        CellAlign::Right => ("  ", " "),
                    };
                    self.out
                        .push_str(&format!("{left}{star}{body}{star}{right}{bars}"));
                }
                self.flush();
            }
        }
    }
}

fn marker(style: ListStyle, number: Option<u32>) -> String {
    match style {
        ListStyle::Bullet => "*".to_string(),
        ListStyle::Decimal => format!("{}.", number.unwrap_or(1)),
        ListStyle::UpperAlpha => "A.".to_string(),
        ListStyle::LowerAlpha => "a.".to_string(),
        ListStyle::UpperRoman => "I.".to_string(),
        ListStyle::LowerRoman => "i.".to_string(),
    }
}

/// Counts what the current thread allocates.
#[cfg(test)]
mod alloc_guard {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ALLOCS: Cell<usize> = const { Cell::new(0) };
        static CURRENT: Cell<usize> = const { Cell::new(0) };
        static PEAK: Cell<usize> = const { Cell::new(0) };
    }

    struct Counting;

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    // SAFETY: allocation is left to `System`; the counters don't allocate.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            ALLOCS.with(|n| n.set(n.get() + 1));
            let current = CURRENT.with(|n| {
                n.set(n.get() + layout.size());
                n.get()
            });
            PEAK.with(|n| n.set(n.get().max(current)));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            CURRENT.with(|n| n.set(n.get().saturating_sub(layout.size())));
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    /// Number of allocations of `f`, and by how much its memory use rose at most.
    pub fn measure(f: impl FnOnce()) -> (usize, usize) {
        let (allocs, current) = (ALLOCS.get(), CURRENT.get());
        PEAK.set(current);
        f();
        (ALLOCS.get() - allocs, PEAK.get().saturating_sub(current))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Block, CodeTag, Inline, ListItem, Span, TableCell, TableRow, TwikiDoc};
    use crate::emit::{build, collect_inline_text};
    use crate::parse::parse;

    fn write(events: &[Event<'_>]) -> String {
        let mut writer = Writer::new(Vec::new());
        for event in events {
            writer.write_event(event.clone());
        }
        String::from_utf8(writer.finish()).unwrap()
    }

    fn text(s: &str) -> Inline {
        Inline::Text(s.into(), Span::NONE)
    }

    fn paragraph(inlines: Vec<Inline>) -> Block {
        Block::Paragraph {
            inlines,
            span: Span::NONE,
        }
    }

    fn emit(blocks: Vec<Block>) -> String {
        let doc = TwikiDoc {
            blocks,
            span: Span::NONE,
        };
        String::from_utf8(build(&doc)).unwrap()
    }

    /// The text of each paragraph, item, cell and so on, in order.
    fn texts(blocks: &[Block], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                    out.push(collect_inline_text(inlines));
                }
                Block::List { items, .. } => {
                    for item in items {
                        out.push(collect_inline_text(&item.inlines));
                        texts(&item.children, out);
                    }
                }
                Block::DefinitionList { items, .. } => {
                    for item in items {
                        out.push(collect_inline_text(&item.term));
                        out.push(collect_inline_text(&item.desc));
                        texts(&item.children, out);
                    }
                }
                Block::Table { rows, .. } => {
                    for cell in rows.iter().flat_map(|r| &r.cells) {
                        if cell.children.is_empty() {
                            out.push(collect_inline_text(&cell.inlines));
                        }
                        texts(&cell.children, out);
                    }
                }
                Block::Blockquote { children, .. } => texts(children, out),
                Block::CodeBlock { content, .. }
                | Block::Literal { content, .. }
                | Block::Comment { content, .. }
                | Block::RawBlock { content, .. } => out.push(content.clone()),
                Block::HorizontalRule { .. } => out.push("---".into()),
            }
        }
    }

    fn texts_of(blocks: &[Block]) -> Vec<String> {
        let mut out = Vec::new();
        texts(blocks, &mut out);
        out
    }

    const AWKWARD: &[&str] = &[
        "x",
        " ",
        "a ",
        " b",
        "(",
        "*",
        "**",
        "_",
        "__",
        "=",
        "==",
        "*a* b",
        "_a_",
        "=a=",
        "a == b ==",
        "MyPage",
        "Web.MyPage#A",
        "Java",
        "Script",
        "http:",
        "http://x.org/a_b",
        "a@b.org",
        "@b.org",
        "[",
        "[[",
        "[[a]]",
        "]]",
        "]",
        "!",
        "!!",
        "!Foo",
        "%",
        "%TOC%",
        "%A{",
        "}%",
        "TOC%",
        "&",
        "&lt",
        ";",
        "&lt;",
        "<",
        "<b",
        "<b>",
        "</b>",
        ">",
        "<!--",
        "-->",
        "<<|",
        "|>>",
        "|",
        "| a |",
        "^",
        "\\",
        "a\\",
        "---",
        "---+ h",
        "#MyAnchor",
        "* a",
        "1. a",
        "$ a: b",
        "a: b",
        ":",
        "icon:tip a",
        "</blockquote>",
        "<verbatim>",
        "\u{e9}",
        "a\nb",
        "a\tb",
        "100%sure",
        "<nop>",
    ];

    /// Every way to put `inlines` in a document, `split` into two texts that end up next to
    /// each other.
    fn places(a: &[Inline], b: &[Inline]) -> Vec<Vec<Block>> {
        let cell = |inlines: &[Inline], is_header| TableCell {
            inlines: inlines.to_vec(),
            is_header,
            ..TableCell::default()
        };
        let item = |inlines: &[Inline], children| ListItem {
            inlines: inlines.to_vec(),
            children,
            ..ListItem::default()
        };
        let list = |items| Block::List {
            style: ListStyle::Bullet,
            items,
            span: Span::NONE,
        };
        let table = |cells| Block::Table {
            rows: vec![TableRow {
                cells,
                span: Span::NONE,
            }],
            span: Span::NONE,
        };
        let code = || Block::CodeBlock {
            content: "c".into(),
            tag: CodeTag::Verbatim,
            attrs: String::new(),
            span: Span::NONE,
        };
        let quote = |children| Block::Blockquote {
            attrs: String::new(),
            children,
            span: Span::NONE,
        };
        let heading = |html| Block::Heading {
            level: 2,
            no_toc: false,
            html,
            inlines: a.to_vec(),
            span: Span::NONE,
        };
        let (pa, pb) = (|| paragraph(a.to_vec()), || paragraph(b.to_vec()));
        vec![
            vec![pa(), pb()],
            vec![heading(false), pb()],
            vec![heading(true), pb()],
            vec![list(vec![item(a, vec![]), item(b, vec![])])],
            vec![list(vec![item(a, vec![code(), pb()])]), pb()],
            vec![list(vec![item(a, vec![heading(false)]), item(b, vec![])])],
            vec![table(vec![cell(a, false), cell(b, false)])],
            vec![table(vec![cell(a, true), cell(b, true)]), pb()],
            vec![table(vec![
                TableCell {
                    children: vec![pa(), list(vec![item(b, vec![])])],
                    ..TableCell::default()
                },
                cell(b, false),
            ])],
            vec![quote(vec![pa(), pb()]), pb()],
            vec![Block::DefinitionList {
                items: vec![crate::DefinitionItem {
                    term: a.to_vec(),
                    desc: b.to_vec(),
                    ..Default::default()
                }],
                span: Span::NONE,
            }],
        ]
    }

    fn assert_text_survives(a: &[Inline], b: &[Inline]) {
        for blocks in places(a, b) {
            let written = emit(blocks.clone());
            let read = parse(&written).0.blocks;
            assert_eq!(texts_of(&read), texts_of(&blocks), "{blocks:?}\n{written}");
        }
    }

    #[test]
    fn text_in_neighboring_units_stays_text() {
        for a in AWKWARD {
            for b in AWKWARD {
                assert_text_survives(&[text(a)], &[text(b)]);
            }
        }
    }

    #[test]
    fn text_around_markup_stays_text() {
        let s = Span::NONE;
        for a in AWKWARD {
            for b in AWKWARD {
                let inner = || vec![text(a)];
                let spans = [
                    Inline::Bold(inner(), s),
                    Inline::Italic(inner(), s),
                    Inline::BoldItalic(inner(), s),
                    Inline::Underline(inner(), s),
                    Inline::Code(crate::encode_code(a), s),
                    Inline::BoldCode(crate::encode_code(a), s),
                    Inline::Link {
                        url: "u".into(),
                        label: inner(),
                        span: s,
                    },
                ];
                for span in spans {
                    let around = [text(b), span.clone(), text(b)];
                    assert_text_survives(&around, &[text("x")]);
                    assert_text_survives(&[Inline::Bold(vec![span, text(b)], s)], &[text("x")]);
                }
            }
        }
    }

    #[test]
    fn leaves_keep_their_kind_and_text_next_to_text() {
        let s = Span::NONE;
        let leaves = [
            Inline::Autolink {
                url: "http://x.org".into(),
                email: false,
                span: s,
            },
            Inline::Autolink {
                url: "a@b.org".into(),
                email: true,
                span: s,
            },
            Inline::WikiWord {
                word: "Sandbox.WebHome".into(),
                span: s,
            },
            Inline::Link {
                url: String::new(),
                label: vec![text("x")],
                span: s,
            },
            Inline::Escape {
                source: "!Foo".into(),
                text: "Foo".into(),
                span: s,
            },
            Inline::Verbatim {
                content: "a *b*\n\n| c |".into(),
                tag: CodeTag::Verbatim,
                attrs: String::new(),
                span: s,
            },
            Inline::Image {
                url: "a|b>".into(),
                alt: "c \"d".into(),
                attrs: vec![],
                span: s,
            },
        ];
        for leaf in leaves {
            for a in ["", "a", "a ", "(", "!", "[", "*"] {
                for b in ["", "b", " b", ".", ".B", "]", "/", "*"] {
                    let expected = [text(a), leaf.clone(), text(b)];
                    let written = emit(vec![paragraph(expected.to_vec())]);
                    // Space next to a code block is not text.
                    let read = texts_of(&parse(&written).0.blocks)
                        .concat()
                        .replace(' ', "");
                    let expected = collect_inline_text(&expected).replace(' ', "");
                    assert_eq!(read, expected, "{written}");
                }
            }
        }
    }

    #[test]
    fn prose_stays_readable() {
        for (input, expected) in [
            (
                "I use JavaScript. It's good - really.",
                "I use !JavaScript. It's good - really.",
            ),
            ("2 * 3 = 6, a_b_c & 50% <3", "2 * 3 = 6, a_b_c & 50% <3"),
            ("*a* [[b]] %TOC%", "&#42;a* &#91;[b]] &#37;TOC%"),
        ] {
            assert_eq!(
                emit(vec![paragraph(vec![text(input)])]),
                format!("{expected}\n\n")
            );
        }
        let mixed = vec![
            text("Our GitHub "),
            Inline::Bold(vec![text("is")], Span::NONE),
            text(" f"),
            Inline::Bold(vec![text("oo")], Span::NONE),
            text("."),
        ];
        assert_eq!(
            emit(vec![paragraph(mixed)]),
            "Our !GitHub *is* f<b>oo</b>.\n\n"
        );
    }

    #[test]
    fn code_is_not_markup_to_twiki() {
        for (code, expected) in [
            ("%TOC%", "=&#37;TOC%="),
            ("[[a]]", "=&#91;[a]]="),
            ("see MyPage", "=see &#77;yPage="),
            ("x = 1", "=x = 1="),
            ("\u{e9}", "=\u{e9}="),
        ] {
            let inline = Inline::Code(crate::encode_code(code), Span::NONE);
            assert_eq!(
                emit(vec![paragraph(vec![inline])]),
                format!("{expected}\n\n")
            );
        }
    }

    #[test]
    fn non_ascii_code_where_the_indicator_does_not_fit() {
        for code in ["\u{e9}", "&\u{e9}", "&amp;\u{e9}"] {
            let inlines = vec![text("JavaScript"), Inline::Code(code.into(), Span::NONE)];
            let read = parse(&emit(vec![paragraph(inlines.clone())])).0.blocks;
            assert_eq!(texts_of(&read), [collect_inline_text(&inlines)]);
        }
    }

    #[test]
    fn matches_emit_and_round_trips() {
        let inputs = [
            "---+!! Title\nIntro with *bold* and _italic_, __both__ and ==code==.\n",
            "---+ !! A\n---++ b !! c %NOTOC%\n<h3>d *e*</h3>\n<hr />\nf\n",
            "   * a\n      1. b\n      A. c\n   * d\n     more\n\n   $ t: d\n   u: e\n",
            "   * a\n   <h2>b</h2>\n   <hr />\n   * MyPage\n     | x\n",
            "| *A* |  c  |   r |\n| wide ||\\\n  x |\n|^| y | z |\n",
            "| a |>>\n   * b\n\n| c | d |\n<<|>> *e* <<||\n| f |\n",
            "<blockquote>\n   * q\n   <verbatim>\nx\n   </verbatim>\n   after\n</blockquote>\ntail",
            "#MyAnchor\nSee Web.MyTopic#There, http://x.org/a. and a@b.org !NotLinked &amp; %DATE%\n",
            "<u>x *y* z</u> <span class=\"c\">s</span> <br /> <img src='a' width=\"3\"/> <div>\n",
            "   * Ex: <verbatim>\nint *a* b;\n\n| x |\n</verbatim> and <pre>c</pre>\n",
            "a <!-- b\n\nc --> d %SEARCH{\"x\"\n\nformat=\"| y |\"\n}% e\n",
            "<script>\n  a\n\n  *b*\n</script>\n",
            "100%sure a <b c [[ d %A{ x }% * ** _ __ a\\\n\nb\\",
            "=a =b= c= ==d= =%A{= _a __b_ __a _b_ c__ *a _b_* (*c*) *d*, *_e_*\n",
            "[[a][*b* c]] [[a]b]] *x [[u][*v*]] y* [[MyPage]] <b>MyPage</b> \"http://x\"\n",
            "a !%DATE% ! b !@c %BR%*d* &bogus; & <noautolink>RedHat</noautolink> RedHat\n",
        ];
        for input in inputs {
            let (doc, _) = parse(input);
            let emitted = String::from_utf8(build(&doc)).unwrap();
            let events: Vec<_> = crate::events(input.as_bytes()).collect();
            assert_eq!(write(&events), emitted);
            assert_eq!(
                parse(&emitted).0.strip_spans(),
                doc.strip_spans(),
                "{emitted}"
            );
        }
    }

    #[test]
    fn each_paragraph_is_written_when_it_ends() {
        let mut writer = Writer::new(Vec::new());
        writer.write_event(Event::StartParagraph);
        writer.write_event(Event::Text("Hello".into()));
        writer.write_event(Event::EndParagraph);
        assert_eq!(writer.sink, b"Hello\n\n");
    }

    fn write_sections(sections: usize) {
        let mut writer = Writer::new(std::io::sink());
        for _ in 0..sections {
            writer.write_event(Event::StartHeading {
                level: 2,
                no_toc: false,
                html: false,
            });
            writer.write_event(Event::Text("Section".into()));
            writer.write_event(Event::EndHeading);
            writer.write_event(Event::StartList {
                style: ListStyle::Bullet,
            });
            for _ in 0..3 {
                writer.write_event(Event::StartListItem {
                    number: None,
                    icon: None,
                });
                writer.write_event(Event::Text("An item with ".into()));
                writer.write_event(Event::StartBold);
                writer.write_event(Event::Text("bold".into()));
                writer.write_event(Event::EndBold);
                writer.write_event(Event::EndListItem);
            }
            writer.write_event(Event::EndList);
        }
        writer.finish();
    }

    #[test]
    fn allocations_grow_linearly() {
        let (small, _) = alloc_guard::measure(|| write_sections(200));
        let (large, _) = alloc_guard::measure(|| write_sections(2000));
        assert!(large < small * 11, "{small} for 200, {large} for 2000");
    }

    #[test]
    fn memory_does_not_grow_with_the_document() {
        let (_, small) = alloc_guard::measure(|| write_sections(200));
        let (_, large) = alloc_guard::measure(|| write_sections(2000));
        assert!(large < small * 2, "{small} for 200, {large} for 2000");
    }
}
