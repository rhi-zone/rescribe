use super::COLOR_NAMES;
use crate::ast::{CursorSaveForm, PositionForm, Severity as Level};
use crate::scan::is_c1;
use crate::style::StyleState;
use crate::{
    AnsiDoc, AnsiNode, Color, CursorDirection, EraseMode, Frame, LineEnding, Script, StringPart,
    StringTerminator, Style, UnderlineShape,
};
use rescribe_core::{
    ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
    WarningKind,
};
use rescribe_format_api::Parse as _;
use rescribe_std::{node, prop};
use std::borrow::Cow;

/// Parse ANSI-formatted text into a document.
pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
    parse_with_options(input, &ParseOptions::default())
}

/// Parse ANSI-formatted text with options.
pub fn parse_with_options(
    input: &str,
    _options: &ParseOptions,
) -> Result<ConversionResult<Document>, ParseError> {
    let (ansi, diagnostics) = AnsiDoc::parse(input.as_bytes());
    let mut reader = Reader::default();
    // The others are about sequences that are well formed and kept as raw
    // content. A malformed one is kept too, but a terminal may read it or what
    // comes after it differently.
    for diagnostic in diagnostics
        .iter()
        .filter(|d| d.severity == Level::Warning || d.code == "ansi::unknown-sgr")
    {
        let sequence = &input[diagnostic.span.start..diagnostic.span.end];
        let start: String = sequence.chars().take(40).collect();
        reader.lost(format!("{}: {start:?}", diagnostic.message));
    }
    let mut style = StyleState::default();
    let mut nodes = ansi.nodes.iter().peekable();
    while let Some(ansi_node) = nodes.next() {
        if let AnsiNode::Text { text, style, .. } = ansi_node {
            // The parser splits very long text.
            let mut text = Cow::Borrowed(text);
            while let Some(AnsiNode::Text { text: more, .. }) =
                nodes.next_if(|n| matches!(n, AnsiNode::Text { .. }))
            {
                text.to_mut().push_str(more);
            }
            reader.text(&text, style);
        } else {
            reader.node(ansi_node, &style.current);
            style.observe(&ansi_node.as_event());
        }
    }
    reader.end();
    if !style.current.is_empty() {
        reader.lost("style left in effect at the end of the input".into());
    }
    let document = Document::new().with_content(Node::new(node::DOCUMENT).children(reader.blocks));
    Ok(ConversionResult::with_warnings(document, reader.warnings))
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Node>,
    /// The open paragraph's inlines; empty when none is open.
    paragraph: Vec<Node>,
    /// The OSC 8 link in effect, without children, and its text so far in the
    /// open paragraph.
    link: Option<Node>,
    link_text: Vec<Node>,
    /// The link in effect has been added to a paragraph.
    link_placed: bool,
    /// The parts so far of a control string that the parser split.
    string: Vec<u8>,
    /// Line endings since the last other content.
    newlines: Vec<LineEnding>,
    warnings: Vec<FidelityWarning>,
}

impl Reader {
    fn lost(&mut self, message: String) {
        self.warnings.push(FidelityWarning::new(
            Severity::Minor,
            WarningKind::FeatureLost("ansi".into()),
            message,
        ));
    }

    fn text(&mut self, text: &str, style: &Style) {
        self.settle(false);
        // C1 controls are kept, but not as text that another format's writer
        // could pass on to a terminal.
        for piece in text.split_inclusive(is_c1) {
            let end = piece.trim_end_matches(is_c1).len();
            let (printable, control) = piece.split_at(end);
            if !printable.is_empty() {
                self.inline(styled_text(printable, style));
            }
            if !control.is_empty() {
                self.inline(raw_content(node::RAW_INLINE, control));
            }
        }
    }

    /// `style` is the rendition in effect before `n`.
    fn node(&mut self, n: &AnsiNode, style: &Style) {
        match n {
            AnsiNode::Newline { ending, .. } => self.newlines.push(*ending),
            // Its effect is on the style of what comes after it.
            AnsiNode::SetStyle { .. } => {}
            AnsiNode::ControlString { data, part, .. } => {
                self.string.extend_from_slice(data);
                if matches!(part, StringPart::Whole | StringPart::Last) {
                    let data = std::mem::take(&mut self.string);
                    let content = String::from_utf8_lossy(&data);
                    self.raw(|kind| raw_content(kind, &content));
                }
            }
            AnsiNode::Hyperlink {
                params,
                url,
                terminator,
                ..
            } => {
                self.settle(false);
                self.end_link();
                self.link = (!url.is_empty()).then(|| {
                    let mut link = Node::new(node::LINK).prop(prop::URL, url.as_str());
                    if !params.is_empty() {
                        link = link.prop("ansi:params", params.as_str());
                    }
                    if *terminator == StringTerminator::St {
                        link = link.prop("ansi:terminator", "st");
                    }
                    link
                });
            }
            _ => self.raw(|kind| {
                let raw = control(kind, n);
                match style.bg {
                    Some(color) if erases(n) => raw.prop(prop::STYLE_BG_COLOR, color_name(color)),
                    _ => raw,
                }
            }),
        }
    }

    /// Add a raw node of the kind that fits here.
    fn raw(&mut self, make: impl Fn(&str) -> Node) {
        self.settle(false);
        if self.in_paragraph() {
            self.inline(make(node::RAW_INLINE));
        } else {
            self.blocks.push(make(node::RAW_BLOCK));
        }
    }

    fn end(&mut self) {
        if self.link.is_some() && !self.link_placed && self.link_text.is_empty() {
            self.settle(false);
        }
        self.end_link();
        self.settle(true);
    }

    fn in_paragraph(&self) -> bool {
        !self.paragraph.is_empty() || !self.link_text.is_empty()
    }

    fn inline(&mut self, n: Node) {
        if self.link.is_some() {
            self.link_text.push(n);
        } else {
            self.paragraph.push(n);
        }
    }

    /// Turn the line endings seen since the last content into what they mean,
    /// now that more content or the end of the document follows.
    fn settle(&mut self, end: bool) {
        let newlines = std::mem::take(&mut self.newlines);
        let written: String = newlines.iter().map(|ending| ending.as_str()).collect();
        if !self.in_paragraph() {
            if !newlines.is_empty() {
                self.blocks.push(raw_content(node::RAW_BLOCK, &written));
            }
        } else if end || newlines.len() > 1 {
            self.place_link();
            let mut paragraph =
                Node::new(node::PARAGRAPH).children(std::mem::take(&mut self.paragraph));
            if written != "\n\n" {
                paragraph = paragraph.prop("ansi:end", written);
            }
            self.blocks.push(paragraph);
        } else if let [ending] = newlines[..] {
            let mut line_break = Node::new(node::LINE_BREAK);
            if ending == LineEnding::CrLf {
                line_break = line_break.prop("ansi:newline", "crlf");
            }
            self.inline(line_break);
        }
    }

    /// Move the link's text so far into the paragraph. The link stays in effect.
    fn place_link(&mut self) {
        if let Some(link) = &self.link
            && !self.link_text.is_empty()
        {
            let text = std::mem::take(&mut self.link_text);
            self.paragraph.push(link.clone().children(text));
            self.link_placed = true;
        }
    }

    fn end_link(&mut self) {
        self.place_link();
        if let Some(link) = self.link.take()
            && !std::mem::take(&mut self.link_placed)
        {
            // Empty content rather than none: this link has no text to show.
            self.paragraph.push(link.prop(prop::CONTENT, ""));
        }
    }
}

fn raw_content(kind: &str, content: &str) -> Node {
    Node::new(kind)
        .prop(prop::FORMAT, "ansi")
        .prop(prop::CONTENT, content)
}

/// Whether a control function can fill part of the screen with the background
/// color. Beyond ED and EL there are ECH, ICH, DCH, IL, DL, SU and SD.
fn erases(n: &AnsiNode) -> bool {
    match n {
        AnsiNode::EraseDisplay { .. } | AnsiNode::EraseLine { .. } => true,
        AnsiNode::RawEscape { content, .. } => {
            content.starts_with("\x1b[") && content.ends_with(['X', '@', 'P', 'L', 'M', 'S', 'T'])
        }
        _ => false,
    }
}

/// Describe a control function on a raw node.
fn control(kind: &str, n: &AnsiNode) -> Node {
    let raw = Node::new(kind).prop(prop::FORMAT, "ansi");
    let typed = |name: &str| raw.clone().prop("ansi:type", name);
    let erase = |name: &str, mode: &EraseMode| {
        typed(name).prop(
            "ansi:mode",
            match mode {
                EraseMode::ToEnd => "to-end",
                EraseMode::ToBeginning => "to-beginning",
                EraseMode::All => "all",
                EraseMode::Scrollback => "scrollback",
            },
        )
    };
    let saved = |name: &str, form: &CursorSaveForm| match form {
        CursorSaveForm::Csi => typed(name),
        CursorSaveForm::Dec => typed(name).prop("ansi:form", "dec"),
    };
    match n {
        AnsiNode::CursorMove {
            direction, count, ..
        } => typed(match direction {
            CursorDirection::Up => "cursor-up",
            CursorDirection::Down => "cursor-down",
            CursorDirection::Forward => "cursor-forward",
            CursorDirection::Back => "cursor-back",
        })
        .prop("ansi:count", i64::from(*count)),
        AnsiNode::CursorPosition { row, col, form, .. } => {
            let position = typed("cursor-position")
                .prop("ansi:row", i64::from(*row))
                .prop("ansi:col", i64::from(*col));
            match form {
                PositionForm::Cup => position,
                PositionForm::Hvp => position.prop("ansi:form", "hvp"),
            }
        }
        AnsiNode::EraseDisplay { mode, .. } => erase("erase-display", mode),
        AnsiNode::EraseLine { mode, .. } => erase("erase-line", mode),
        AnsiNode::CursorVisibility { visible: true, .. } => typed("cursor-show"),
        AnsiNode::CursorVisibility { visible: false, .. } => typed("cursor-hide"),
        AnsiNode::SaveCursor { form, .. } => saved("save-cursor", form),
        AnsiNode::RestoreCursor { form, .. } => saved("restore-cursor", form),
        AnsiNode::ScrollRegion { top, bottom, .. } => {
            let region = typed("scroll-region").prop("ansi:top", i64::from(*top));
            match bottom {
                Some(bottom) => region.prop("ansi:bottom", i64::from(*bottom)),
                None => region,
            }
        }
        AnsiNode::Control { byte, .. } => raw.prop(prop::CONTENT, char::from(*byte).to_string()),
        AnsiNode::RawEscape { content, .. } => raw.prop(prop::CONTENT, content.as_str()),
        // The input is a `str`, so the parser finds no invalid UTF-8 in it.
        AnsiNode::RawBytes { .. }
        | AnsiNode::Text { .. }
        | AnsiNode::Newline { .. }
        | AnsiNode::SetStyle { .. }
        | AnsiNode::ControlString { .. }
        | AnsiNode::Hyperlink { .. } => unreachable!("not a control function: {n:?}"),
    }
}

fn styled_text(text: &str, style: &Style) -> Node {
    let mut span = Node::new(node::SPAN);
    let flags = [
        (style.dim, "style:dim"),
        (style.blink || style.rapid_blink, "style:blink"),
        (style.rapid_blink, "ansi:rapid-blink"),
        (style.reverse, "style:reverse"),
        (style.hidden, "style:hidden"),
        (style.overline, "style:overline"),
        (style.double_underline, "style:double-underline"),
        (style.fraktur, "ansi:fraktur"),
        (style.proportional, "ansi:proportional"),
    ];
    for (_, name) in flags.iter().filter(|(on, _)| *on) {
        span = span.prop(*name, true);
    }
    let colors = [
        (style.fg, prop::STYLE_COLOR),
        (style.bg, prop::STYLE_BG_COLOR),
        (style.underline_color, "style:underline-color"),
    ];
    for (color, name) in colors {
        if let Some(color) = color {
            span = span.prop(name, color_name(color));
        }
    }
    if let Some(shape) = style.underline_shape {
        span = span.prop(
            "ansi:underline-shape",
            match shape {
                UnderlineShape::Curly => "curly",
                UnderlineShape::Dotted => "dotted",
                UnderlineShape::Dashed => "dashed",
            },
        );
    }
    if style.font != 0 {
        span = span.prop("ansi:font", i64::from(style.font));
    }
    if let Some(frame) = style.frame {
        span = span.prop(
            "ansi:frame",
            match frame {
                Frame::Framed => "framed",
                Frame::Encircled => "encircled",
            },
        );
    }
    if let Some(ideogram) = style.ideogram {
        span = span.prop("ansi:ideogram", i64::from(ideogram));
    }

    let mut inner = Node::new(node::TEXT).prop(prop::CONTENT, text);
    if !span.props.is_empty() {
        inner = span.child(inner);
    }
    let wrappers = [
        (style.script == Some(Script::Super), node::SUPERSCRIPT),
        (style.script == Some(Script::Sub), node::SUBSCRIPT),
        (style.underline, node::UNDERLINE),
        (style.strikethrough, node::STRIKEOUT),
        (style.italic, node::EMPHASIS),
        (style.bold, node::STRONG),
    ];
    for (_, kind) in wrappers.iter().filter(|(on, _)| *on) {
        inner = Node::new(*kind).child(inner);
    }
    inner
}

fn color_name(color: Color) -> String {
    match color {
        Color::Standard(n) => format!("ansi-{}", COLOR_NAMES[usize::from(n)]),
        Color::Bright(n) => format!("ansi-bright-{}", COLOR_NAMES[usize::from(n)]),
        Color::Palette(n) => format!("ansi-palette-{n}"),
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(input: &str) -> Vec<String> {
        let doc = parse(input).unwrap().value;
        doc.content
            .children
            .iter()
            .map(|n| n.kind.as_str().to_string())
            .collect()
    }

    #[test]
    fn blank_lines_separate_paragraphs() {
        assert_eq!(kinds("a\nb\n\nc\n"), ["paragraph", "paragraph"]);
        // Not even with a reset between the line endings.
        assert_eq!(kinds("\x1b[1ma\n\x1b[0m\nb"), ["paragraph", "paragraph"]);
    }

    #[test]
    fn a_control_function_does_not_split_a_paragraph() {
        assert_eq!(kinds("\x1b[2Ja\x1b[Kb"), ["raw_block", "paragraph"]);
    }

    #[test]
    fn link_text_keeps_its_style() {
        let doc = parse("\x1b]8;;http://x\x07a\x1b[1mb\x1b]8;;\x07c")
            .unwrap()
            .value;
        let paragraph = &doc.content.children[0];
        assert_eq!(paragraph.children.len(), 2);
        let link = &paragraph.children[0];
        assert_eq!(link.props.get_str(prop::URL), Some("http://x"));
        assert_eq!(link.children[1].kind.as_str(), node::STRONG);
    }

    #[test]
    fn a_link_without_text_is_kept() {
        let doc = parse("\x1b]8;;http://x\x07\x1b]8;;\x07").unwrap().value;
        let link = &doc.content.children[0].children[0];
        assert_eq!(link.kind.as_str(), node::LINK);
        assert_eq!(link.props.get_str(prop::URL), Some("http://x"));
        assert!(link.children.is_empty());
        // One whose text is all in an earlier paragraph isn't repeated.
        let doc = parse("\x1b]8;;http://x\x07a\n\n\x1b]8;;\x07b")
            .unwrap()
            .value;
        assert_eq!(doc.content.children[1].children.len(), 1);
    }

    #[test]
    fn erasing_keeps_the_background() {
        let doc = parse("\x1b[44m\x1b[K\x1b[3X\x1b[0m\x1b[K").unwrap().value;
        let color = |i: usize| doc.content.children[i].props.get_str(prop::STYLE_BG_COLOR);
        assert_eq!(color(0), Some("ansi-blue"));
        assert_eq!(color(1), Some("ansi-blue"));
        assert_eq!(color(2), None);
    }

    #[test]
    fn long_runs_are_joined_again() {
        let long = "x".repeat(crate::scan::MAX_PENDING * 2 + 5);
        let doc = parse(&format!("{long}\x1bPq{long}\x1b\\")).unwrap().value;
        let paragraph = &doc.content.children[0];
        assert_eq!(paragraph.children.len(), 2);
        assert_eq!(
            paragraph.children[0].props.get_str(prop::CONTENT),
            Some(long.as_str())
        );
        assert_eq!(
            paragraph.children[1].props.get_str(prop::CONTENT),
            Some(format!("\x1bPq{long}\x1b\\").as_str())
        );
    }

    #[test]
    fn a_long_image_is_raw_content() {
        let image = format!("\x1b]1337;File=inline=1:{}\x07", "A".repeat(100_000));
        let result = parse(&format!("a{image}b")).unwrap();
        let paragraph = &result.value.content.children[0];
        assert_eq!(paragraph.children.len(), 3);
        assert_eq!(paragraph.children[1].kind.as_str(), node::RAW_INLINE);
        assert_eq!(
            paragraph.children[1].props.get_str(prop::CONTENT),
            Some(image.as_str())
        );
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn malformed_sequences_are_reported() {
        let long = format!("\x1b]{}", "A".repeat(100_000));
        for input in ["\x1b[1\nm", "\x1b[1", "\x1b]0;title", long.as_str()] {
            let warnings = parse(input).unwrap().warnings;
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].message.len() < 200);
        }
        assert!(parse("\x1b(B\x1b]0;title\x07").unwrap().warnings.is_empty());
    }

    #[test]
    fn c1_controls_are_not_text() {
        let doc = parse("a\u{9b}2J").unwrap().value;
        let paragraph = &doc.content.children[0];
        assert_eq!(paragraph.children.len(), 3);
        assert_eq!(paragraph.children[1].kind.as_str(), node::RAW_INLINE);
        assert_eq!(
            paragraph.children[2].props.get_str(prop::CONTENT),
            Some("2J")
        );
    }

    #[test]
    fn lost_styles_are_reported() {
        assert_eq!(parse("\x1b[999ma\x1b[0m").unwrap().warnings.len(), 1);
        assert_eq!(parse("\x1b[1ma").unwrap().warnings.len(), 1);
    }
}
