use super::COLOR_NAMES;
use crate::ast::{CursorSaveForm, PositionForm};
use crate::scan::is_c1;
use crate::{
    AnsiDoc, AnsiNode, Color, CursorDirection, Emit as _, EraseMode, Event, Frame, LineEnding,
    Script, Span, StringTerminator, Style, UnderlineShape,
};
use rescribe_core::{
    ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue, Severity,
    WarningKind,
};
use rescribe_std::{node, prop};

/// Emit a document as ANSI-formatted text.
pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    emit_with_options(doc, &EmitOptions::default())
}

/// Emit a document as ANSI-formatted text with custom options.
pub fn emit_with_options(
    doc: &Document,
    _options: &EmitOptions,
) -> Result<ConversionResult<Vec<u8>>, EmitError> {
    let mut builder = Builder {
        nodes: Vec::new(),
        warnings: Vec::new(),
        prefixes: Vec::new(),
        line_start: true,
        in_row: false,
    };
    builder.blocks(&doc.content.children);
    let ansi = AnsiDoc {
        nodes: builder.nodes,
        span: Span::NONE,
    };
    Ok(ConversionResult::with_warnings(
        ansi.emit(),
        builder.warnings,
    ))
}

struct Builder {
    nodes: Vec<AnsiNode>,
    warnings: Vec<FidelityWarning>,
    /// What each enclosing quote or list item puts at the start of a line.
    prefixes: Vec<String>,
    line_start: bool,
    /// Inside a table row, which has to stay on one line.
    in_row: bool,
}

impl Builder {
    fn push(&mut self, event: Event<'_>) {
        self.nodes.push(AnsiNode::from_event(event, Span::NONE));
    }

    fn warn(&mut self, kind: WarningKind, message: impl Into<String>) {
        self.warnings
            .push(FidelityWarning::new(Severity::Minor, kind, message));
    }

    fn begin_line(&mut self) {
        if std::mem::take(&mut self.line_start) && !self.prefixes.is_empty() {
            let prefix = self.prefixes.concat();
            self.push(Event::Text {
                text: prefix.into(),
                style: Style::default(),
            });
        }
    }

    fn newline(&mut self, ending: LineEnding) {
        if self.in_row {
            self.text(" ", Style::default());
            self.warn(
                WarningKind::Simplified(node::TABLE_CELL.into()),
                "line break in a table cell replaced with a space",
            );
            return;
        }
        if self.line_start {
            let prefix = self.prefixes.concat();
            if !prefix.trim_end().is_empty() {
                self.push(Event::Text {
                    text: prefix.trim_end().into(),
                    style: Style::default(),
                });
            }
        }
        self.push(Event::Newline(ending));
        self.line_start = true;
    }

    fn end_line(&mut self) {
        if !self.line_start {
            self.newline(LineEnding::Lf);
        }
    }

    fn end_block(&mut self) {
        self.newline(LineEnding::Lf);
        self.newline(LineEnding::Lf);
    }

    fn text(&mut self, text: &str, style: Style) {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.newline(LineEnding::Lf);
            }
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            self.begin_line();
            // The terminal would act on control characters.
            let visible: String = line.chars().map(printable).collect();
            if visible != line {
                self.warn(
                    WarningKind::Simplified("control character".into()),
                    "control characters in text replaced with visible ones",
                );
            }
            self.push(Event::Text {
                text: visible.into(),
                style,
            });
        }
    }

    fn blocks(&mut self, nodes: &[Node]) {
        for n in nodes {
            self.block(n);
        }
    }

    fn inlines(&mut self, nodes: &[Node], style: Style) {
        for (i, n) in nodes.iter().enumerate() {
            if i > 0 && (is_block(n) || is_block(&nodes[i - 1])) {
                self.text(" ", style);
                self.warn(
                    WarningKind::Simplified(n.kind.as_str().to_string()),
                    "blocks joined on one line",
                );
            }
            self.inline(n, style);
        }
    }

    fn block(&mut self, n: &Node) {
        let plain = Style::default();
        let bold = Style {
            bold: true,
            ..plain
        };
        self.check_props(n);
        match n.kind.as_str() {
            node::DOCUMENT
            | node::DIV
            | node::FIGURE
            | node::TABLE_HEAD
            | node::TABLE_BODY
            | node::TABLE_FOOT => self.blocks(&n.children),
            node::PARAGRAPH => {
                self.inlines(&n.children, plain);
                match n.props.get_str("ansi:end") {
                    Some(end) if self.prefixes.is_empty() => {
                        for line in end.split_inclusive('\n') {
                            self.newline(match line {
                                "\r\n" => LineEnding::CrLf,
                                _ => LineEnding::Lf,
                            });
                        }
                    }
                    _ => self.end_block(),
                }
            }
            node::HEADING => {
                self.rendered(n);
                let level = n.props.get_int(prop::LEVEL).unwrap_or(1).clamp(1, 6);
                self.text(&"#".repeat(level as usize), bold);
                self.text(" ", bold);
                self.inlines(&n.children, bold);
                self.end_block();
            }
            node::CODE_BLOCK => {
                self.rendered(n);
                if let Some(language) = n.props.get_str(prop::LANGUAGE).filter(|l| !l.is_empty()) {
                    let dim = Style { dim: true, ..plain };
                    self.text(language, dim);
                    self.newline(LineEnding::Lf);
                }
                self.text(n.props.get_str(prop::CONTENT).unwrap_or(""), plain);
                self.end_block();
            }
            node::BLOCKQUOTE => {
                self.rendered(n);
                self.prefixes.push("│ ".into());
                self.blocks(&n.children);
                self.end_line();
                self.prefixes.pop();
                self.newline(LineEnding::Lf);
            }
            node::LIST => {
                self.list(n);
                self.newline(LineEnding::Lf);
            }
            node::LIST_ITEM => self.list_item(n, "• "),
            node::FOOTNOTE_DEF => {
                self.rendered(n);
                let label = match n.props.get_str(prop::LABEL) {
                    Some(label) if !label.is_empty() => format!("[{label}] "),
                    _ => String::new(),
                };
                self.labeled(&label, &n.children);
                self.newline(LineEnding::Lf);
            }
            node::TABLE | node::DEFINITION_LIST => {
                self.rendered(n);
                self.blocks(&n.children);
                self.newline(LineEnding::Lf);
            }
            node::TABLE_ROW => {
                self.in_row = true;
                for cell in &n.children {
                    self.check_props(cell);
                    self.text("│ ", plain);
                    self.inlines(&cell.children, plain);
                    self.text(" ", plain);
                }
                self.text("│", plain);
                self.in_row = false;
                self.newline(LineEnding::Lf);
            }
            node::HORIZONTAL_RULE => {
                self.rendered(n);
                self.text(&"─".repeat(55), plain);
                self.end_block();
            }
            node::RAW_BLOCK | node::RAW_INLINE => self.raw(n),
            node::DEFINITION_TERM => {
                self.inlines(&n.children, bold);
                self.newline(LineEnding::Lf);
            }
            node::DEFINITION_DESC => {
                self.prefixes.push("  ".into());
                self.item_content(&n.children);
                self.prefixes.pop();
            }
            node::CAPTION => {
                self.inlines(&n.children, plain);
                self.newline(LineEnding::Lf);
            }
            _ if n.children.iter().any(is_block) => {
                self.unsupported(n);
                self.blocks(&n.children);
            }
            _ => {
                self.inline(n, plain);
                self.end_block();
            }
        }
    }

    fn list(&mut self, list: &Node) {
        self.rendered(list);
        let ordered = list.props.get_bool(prop::ORDERED).unwrap_or(false);
        let mut number = list.props.get_int(prop::START).unwrap_or(1);
        for item in &list.children {
            if ordered {
                self.list_item(item, &format!("{number}. "));
                number = number.saturating_add(1);
            } else {
                self.list_item(item, "• ");
            }
        }
    }

    fn list_item(&mut self, item: &Node, marker: &str) {
        let checkbox = match item.props.get_bool(prop::CHECKED) {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "",
        };
        let children = if item.kind.as_str() == node::LIST_ITEM {
            &item.children[..]
        } else {
            std::slice::from_ref(item)
        };
        self.labeled(&format!("{marker}{checkbox}"), children);
    }

    /// Content after a label, with its other lines indented to match.
    fn labeled(&mut self, label: &str, children: &[Node]) {
        self.text(label, Style::default());
        self.prefixes.push(" ".repeat(label.chars().count()));
        self.item_content(children);
        self.prefixes.pop();
    }

    /// Blocks without the blank lines around them.
    fn item_content(&mut self, children: &[Node]) {
        for (i, child) in children.iter().enumerate() {
            if i > 0 && is_block(child) {
                self.end_line();
            }
            match child.kind.as_str() {
                node::PARAGRAPH => {
                    self.check_props(child);
                    self.inlines(&child.children, Style::default());
                    self.newline(LineEnding::Lf);
                }
                node::LIST => self.list(child),
                _ if is_block(child) => self.block(child),
                _ => self.inline(child, Style::default()),
            }
        }
        self.end_line();
    }

    fn inline(&mut self, n: &Node, style: Style) {
        let content = n.props.get_str(prop::CONTENT);
        let label = n.props.get_str(prop::LABEL).unwrap_or("");
        match n.kind.as_str() {
            node::TEXT => self.text(content.unwrap_or(""), style),
            node::STRONG => self.inlines(
                &n.children,
                Style {
                    bold: true,
                    ..style
                },
            ),
            node::EMPHASIS => self.inlines(
                &n.children,
                Style {
                    italic: true,
                    ..style
                },
            ),
            node::UNDERLINE => self.inlines(
                &n.children,
                Style {
                    underline: true,
                    ..style
                },
            ),
            node::STRIKEOUT => self.inlines(
                &n.children,
                Style {
                    strikethrough: true,
                    ..style
                },
            ),
            node::SUPERSCRIPT | node::SUBSCRIPT => {
                let script = match n.kind.as_str() {
                    node::SUPERSCRIPT => Script::Super,
                    _ => Script::Sub,
                };
                self.inlines(
                    &n.children,
                    Style {
                        script: Some(script),
                        ..style
                    },
                );
            }
            node::CODE => {
                self.rendered(n);
                self.text(content.unwrap_or(""), Style { dim: true, ..style });
            }
            node::SPAN => {
                let style = self.span_style(n, style);
                self.text(content.unwrap_or(""), style);
                self.inlines(&n.children, style);
            }
            node::LINK => self.link(n, style),
            node::IMAGE => {
                self.text("[", style);
                self.text(n.props.get_str(prop::ALT).unwrap_or("Image"), style);
                self.text("]", style);
                self.warn(
                    WarningKind::UnsupportedNode(node::IMAGE.into()),
                    "image replaced with its alternative text",
                );
            }
            node::LINE_BREAK => self.newline(match n.props.get_str("ansi:newline") {
                Some("crlf") => LineEnding::CrLf,
                _ => LineEnding::Lf,
            }),
            node::SOFT_BREAK => self.text(" ", style),
            node::RAW_INLINE | node::RAW_BLOCK => self.raw(n),
            node::FOOTNOTE_REF => {
                self.rendered(n);
                self.text(&format!("[{label}]"), style);
            }
            node::FOOTNOTE_DEF if label.is_empty() => {
                self.rendered(n);
                self.text("[", style);
                self.inlines(&n.children, style);
                self.text("]", style);
            }
            node::FOOTNOTE_DEF => {
                self.rendered(n);
                self.text(&format!("[{label}] "), style);
                self.inlines(&n.children, style);
            }
            node::PARAGRAPH => {
                self.check_props(n);
                self.inlines(&n.children, style);
            }
            node::QUOTED => {
                self.rendered(n);
                let (left, right) = match n.props.get_str(prop::QUOTE_TYPE) {
                    Some("single") => ("\u{2018}", "\u{2019}"),
                    _ => ("\u{201C}", "\u{201D}"),
                };
                self.text(left, style);
                self.inlines(&n.children, style);
                self.text(right, style);
            }
            "math_inline" | "math_display" => {
                self.rendered(n);
                self.text(n.props.get_str("math:source").unwrap_or(""), style);
            }
            _ => {
                self.unsupported(n);
                self.text(content.unwrap_or(""), style);
                self.inlines(&n.children, style);
            }
        }
    }

    fn link(&mut self, n: &Node, style: Style) {
        let url = n.props.get_str(prop::URL).unwrap_or("");
        let terminator = match n.props.get_str("ansi:terminator") {
            Some("st") => StringTerminator::St,
            _ => StringTerminator::Bel,
        };
        if n.props.get_str(prop::TITLE).is_some_and(|t| !t.is_empty()) {
            self.warn(
                WarningKind::UnsupportedProperty(prop::TITLE.into()),
                "link title dropped",
            );
        }
        if !url.is_empty() {
            self.begin_line();
            let params = n.props.get_str("ansi:params").unwrap_or("");
            let encoded = percent_encode(url);
            if encoded != url {
                self.warn(
                    WarningKind::Simplified(prop::URL.into()),
                    "characters outside printable ASCII in a URL percent-encoded",
                );
            }
            self.push(Event::Hyperlink {
                params: percent_encode(params).replace(';', "%3B").into(),
                url: encoded.into(),
                terminator,
            });
        }
        if n.children.is_empty() {
            self.text(n.props.get_str(prop::CONTENT).unwrap_or(url), style);
        } else {
            self.inlines(&n.children, style);
        }
        if !url.is_empty() {
            self.push(Event::Hyperlink {
                params: "".into(),
                url: "".into(),
                terminator,
            });
        }
    }

    fn raw(&mut self, n: &Node) {
        let format = n.props.get_str(prop::FORMAT).unwrap_or("");
        let bg = n.props.get_str(prop::STYLE_BG_COLOR).and_then(color);
        if bg.is_some() {
            self.push(Event::set_style(Style {
                bg,
                ..Style::default()
            }));
        }
        if let Some(event) = control(n) {
            self.push(event);
        } else if format == "ansi" || format.is_empty() {
            let content = n.props.get_str(prop::CONTENT).unwrap_or("");
            self.push(Event::RawEscape(content.into()));
            self.line_start = content.ends_with('\n') || (self.line_start && content.is_empty());
        } else {
            self.warn(
                WarningKind::UnsupportedNode(n.kind.as_str().to_string()),
                format!("raw {format} content dropped"),
            );
        }
        if bg.is_some() {
            self.push(Event::set_style(Style::default()));
        }
    }

    /// Warn that a node is written as text that only looks like it.
    fn rendered(&mut self, n: &Node) {
        self.warn(
            WarningKind::Simplified(n.kind.as_str().to_string()),
            format!(
                "{} has no ANSI equivalent; written as text",
                n.kind.as_str()
            ),
        );
    }

    /// Warn about layout that a block or table cell asks for and doesn't get.
    fn check_props(&mut self, n: &Node) {
        // The styles of spans and raw nodes are written.
        if matches!(
            n.kind.as_str(),
            node::SPAN | node::RAW_BLOCK | node::RAW_INLINE
        ) {
            return;
        }
        for (name, value) in n.props.iter() {
            let lost = match name.as_str() {
                prop::COLSPAN | prop::ROWSPAN => *value != PropValue::Int(1),
                prop::ALIGN => true,
                _ => name.starts_with("style:") || name.starts_with("layout:"),
            };
            if lost {
                self.warn(
                    WarningKind::UnsupportedProperty(name.clone()),
                    format!("{name} of {} dropped", n.kind.as_str()),
                );
            }
        }
    }

    fn unsupported(&mut self, n: &Node) {
        self.warn(
            WarningKind::UnsupportedNode(n.kind.as_str().to_string()),
            format!("node kind {} written as its content", n.kind.as_str()),
        );
    }

    fn span_style(&mut self, n: &Node, mut style: Style) -> Style {
        for (name, value) in n.props.iter() {
            let understood = match value {
                PropValue::Bool(on) => set_flag(&mut style, name, *on),
                PropValue::String(value) => set_value(&mut style, name, value),
                PropValue::Int(value) => set_number(&mut style, name, *value),
                _ => None,
            };
            if understood.is_none() && name.starts_with("style:") {
                self.warn(
                    WarningKind::UnsupportedProperty(name.clone()),
                    format!("{name} has no SGR equivalent"),
                );
            }
        }
        style
    }
}

fn is_block(n: &Node) -> bool {
    matches!(
        n.kind.as_str(),
        node::PARAGRAPH
            | node::HEADING
            | node::CODE_BLOCK
            | node::BLOCKQUOTE
            | node::LIST
            | node::LIST_ITEM
            | node::TABLE
            | node::TABLE_ROW
            | node::FIGURE
            | node::HORIZONTAL_RULE
            | node::DIV
            | node::RAW_BLOCK
            | node::DEFINITION_LIST
    )
}

fn set_flag(style: &mut Style, name: &str, on: bool) -> Option<()> {
    match name {
        "style:bold" => style.bold = on,
        "style:italic" => style.italic = on,
        "style:underline" => style.underline = on,
        "style:strikethrough" => style.strikethrough = on,
        "style:dim" => style.dim = on,
        "style:blink" => style.blink = on,
        "ansi:rapid-blink" => style.rapid_blink = on,
        "style:reverse" => style.reverse = on,
        "style:hidden" => style.hidden = on,
        "style:overline" => style.overline = on,
        "style:double-underline" => style.double_underline = on,
        "ansi:fraktur" => style.fraktur = on,
        "ansi:proportional" => style.proportional = on,
        _ => return None,
    }
    Some(())
}

fn set_value(style: &mut Style, name: &str, value: &str) -> Option<()> {
    match (name, value) {
        (prop::STYLE_COLOR, _) => style.fg = Some(color(value)?),
        (prop::STYLE_BG_COLOR, _) => style.bg = Some(color(value)?),
        ("style:underline-color", _) => style.underline_color = Some(color(value)?),
        ("ansi:underline-shape", "curly") => style.underline_shape = Some(UnderlineShape::Curly),
        ("ansi:underline-shape", "dotted") => style.underline_shape = Some(UnderlineShape::Dotted),
        ("ansi:underline-shape", "dashed") => style.underline_shape = Some(UnderlineShape::Dashed),
        ("ansi:frame", "framed") => style.frame = Some(Frame::Framed),
        ("ansi:frame", "encircled") => style.frame = Some(Frame::Encircled),
        _ => return None,
    }
    Some(())
}

fn set_number(style: &mut Style, name: &str, value: i64) -> Option<()> {
    match (name, value) {
        ("ansi:font", 0..=9) => style.font = value as u8,
        ("ansi:ideogram", 60..=64) => style.ideogram = Some(value as u8),
        _ => return None,
    }
    Some(())
}

fn color(value: &str) -> Option<Color> {
    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let rgb = u32::from_str_radix(hex, 16).ok()?;
        let [_, r, g, b] = rgb.to_be_bytes();
        return Some(Color::Rgb(r, g, b));
    }
    let name = value.strip_prefix("ansi-")?;
    if let Some(index) = name.strip_prefix("palette-") {
        return index.parse().ok().map(Color::Palette);
    }
    let index = |name| COLOR_NAMES.iter().position(|n| *n == name).map(|i| i as u8);
    match name.strip_prefix("bright-") {
        Some(name) => index(name).map(Color::Bright),
        None => index(name).map(Color::Standard),
    }
}

/// The control function a raw node describes with an `ansi:type` property.
fn control(n: &Node) -> Option<Event<'static>> {
    let number = |name| n.props.get_int(name).and_then(|v| u32::try_from(v).ok());
    let form = n.props.get_str("ansi:form");
    let cursor_move = |direction| Event::CursorMove {
        direction,
        count: number("ansi:count").unwrap_or(1),
    };
    let save_form = match form {
        Some("dec") => CursorSaveForm::Dec,
        _ => CursorSaveForm::Csi,
    };
    let mode = match n.props.get_str("ansi:mode") {
        Some("to-beginning") => EraseMode::ToBeginning,
        Some("all") => EraseMode::All,
        Some("scrollback") => EraseMode::Scrollback,
        _ => EraseMode::ToEnd,
    };
    Some(match n.props.get_str("ansi:type")? {
        "cursor-up" => cursor_move(CursorDirection::Up),
        "cursor-down" => cursor_move(CursorDirection::Down),
        "cursor-forward" => cursor_move(CursorDirection::Forward),
        "cursor-back" => cursor_move(CursorDirection::Back),
        "cursor-position" => Event::CursorPosition {
            row: number("ansi:row").unwrap_or(1),
            col: number("ansi:col").unwrap_or(1),
            form: match form {
                Some("hvp") => PositionForm::Hvp,
                _ => PositionForm::Cup,
            },
        },
        "erase-display" => Event::EraseDisplay(mode),
        "erase-line" => Event::EraseLine(mode),
        "cursor-show" => Event::CursorVisibility(true),
        "cursor-hide" => Event::CursorVisibility(false),
        "save-cursor" => Event::SaveCursor(save_form),
        "restore-cursor" => Event::RestoreCursor(save_form),
        "scroll-region" => Event::ScrollRegion {
            top: number("ansi:top").unwrap_or(1),
            bottom: number("ansi:bottom"),
        },
        _ => return None,
    })
}

/// The visible stand-in for a control character other than tab. Unicode has
/// pictures for the ASCII ones only.
fn printable(c: char) -> char {
    match c {
        '\t' => c,
        _ if is_c1(c) => char::REPLACEMENT_CHARACTER,
        '\x7f' => '\u{2421}',
        '\0'..='\x1f' => char::from_u32(0x2400 + u32::from(c)).unwrap_or(c),
        _ => c,
    }
}

/// OSC 8 allows bytes 32-126 in parameters and URLs.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if matches!(b, 0x20..=0x7e) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rescribe_std::builder::*;

    fn emit_str(doc: &Document) -> String {
        String::from_utf8(emit(doc).unwrap().value).unwrap()
    }

    fn paragraph(text: &str) -> Node {
        Node::new(node::PARAGRAPH).child(Node::new(node::TEXT).prop(prop::CONTENT, text))
    }

    fn doc_of(block: Node) -> Document {
        Document::new().with_content(Node::new(node::DOCUMENT).child(block))
    }

    #[test]
    fn nested_styles_combine() {
        let doc = doc(|d| d.para(|p| p.strong(|s| s.text("a").em(|e| e.text("b")).text("c"))));
        assert_eq!(emit_str(&doc), "\x1b[1ma\x1b[3mb\x1b[0;1mc\x1b[0m\n\n");
    }

    #[test]
    fn link_is_an_osc_8_hyperlink() {
        let doc = doc(|d| d.para(|p| p.link("https://example.com", |l| l.text("click"))));
        assert_eq!(
            emit_str(&doc),
            "\x1b]8;;https://example.com\x07click\x1b]8;;\x07\n\n"
        );
    }

    #[test]
    fn list_markers() {
        let doc = doc(|d| d.bullet_list(|l| l.item(|i| i.text("one")).item(|i| i.text("two"))));
        assert_eq!(emit_str(&doc), "• one\n• two\n\n");
    }

    #[test]
    fn quotes_prefix_every_line() {
        let quote = Node::new(node::BLOCKQUOTE).children([paragraph("a\nb"), paragraph("c")]);
        assert_eq!(emit_str(&doc_of(quote)), "│ a\n│ b\n│\n│ c\n│\n\n");
    }

    #[test]
    fn text_cannot_inject_escapes() {
        let doc = doc(|d| d.para(|p| p.text("\x1b[2J")));
        let result = emit(&doc).unwrap();
        assert_eq!(result.value, "\u{241b}[2J\n\n".as_bytes());
        assert_eq!(result.warnings.len(), 1);

        let doc = doc_of(paragraph("\u{9b}2J"));
        let result = emit(&doc).unwrap();
        assert_eq!(result.value, "\u{fffd}2J\n\n".as_bytes());
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn urls_are_printable_ascii() {
        let doc = doc(|d| d.para(|p| p.link("http://a/é\u{9c}\x07", |l| l.text("x"))));
        let result = emit(&doc).unwrap();
        assert_eq!(
            result.value,
            b"\x1b]8;;http://a/%C3%A9%C2%9C%07\x07x\x1b]8;;\x07\n\n"
        );
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn footnotes_keep_their_label() {
        let note = Node::new(node::FOOTNOTE_DEF)
            .prop(prop::LABEL, "1")
            .children([paragraph("one"), paragraph("two")]);
        assert_eq!(emit_str(&doc_of(note)), "[1] one\n    two\n\n");
        let unlabeled = Node::new(node::FOOTNOTE_DEF).child(paragraph("n"));
        assert_eq!(emit_str(&doc_of(unlabeled)), "n\n\n");
    }

    #[test]
    fn a_table_row_stays_on_one_line() {
        let cell = Node::new(node::TABLE_CELL)
            .prop(prop::COLSPAN, 2)
            .children([paragraph("one"), paragraph("two\nthree")]);
        let row = Node::new(node::TABLE_ROW).child(cell);
        let result = emit(&doc_of(Node::new(node::TABLE).child(row))).unwrap();
        assert_eq!(result.value, "│ one two three │\n\n".as_bytes());
        // The table, the colspan, the joined paragraphs and the line break.
        assert_eq!(result.warnings.len(), 4);
    }

    #[test]
    fn dropped_alignment_is_reported() {
        let aligned = paragraph("x").prop(prop::STYLE_ALIGN, "center");
        assert_eq!(emit(&doc_of(aligned)).unwrap().warnings.len(), 1);
    }

    #[cfg(feature = "reader-ast")]
    #[test]
    fn what_was_read_is_written_back() {
        for input in [
            "a\x1b[1;4:3;38;5;9mb\x1b[0m\nc\r\nd\n\n\ne",
            "\n\x1b[2J\x1b[4;5fx\x1b[Ky\x1b7\x1b8\r",
            "\x1b]8;id=1;http://x\x1b\\a\n\x1b[9mb\x1b]8;;\x1b\\\n\n\x1b(B\x1b[1;5r",
            "\x1b[44m\x1b[K\x1b[0ma\x1b[41m\x1b[2X\x1b[0m\u{9b}b",
            "\x1b]8;;http://x\x07\x1b]8;;\x07a\x1bPq#0\x1b\\b",
        ] {
            let first = super::super::parse(input).unwrap().value;
            let written = emit_str(&first);
            let second = super::super::parse(&written).unwrap().value;
            assert_eq!(
                first.content, second.content,
                "{input:?} written as {written:?}"
            );
        }
    }
}
