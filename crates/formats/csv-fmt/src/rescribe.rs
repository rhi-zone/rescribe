//! AST↔`rescribe::Document` translation for CSV.
//!
//! A [`CsvDoc`](crate::CsvDoc) is one `table`: each row is a `table_row` whose
//! cells are `table_header` (first non-blank row) or `table_cell`, each holding
//! a `text` node. A blank line is a `table_row` without children. Source
//! details are `csv:` properties, set only when they differ from the writer's
//! default: `csv:delimiter` and `csv:bom` on the table, `csv:line-ending` on a
//! row, and `csv:quoted` on a cell.
//!
//! The writer emits the first table of a document and warns about the rest.

const DELIMITER: &str = "csv:delimiter";
const BOM: &str = "csv:bom";
const LINE_ENDING: &str = "csv:line-ending";
const QUOTED: &str = "csv:quoted";

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_delimiter, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_delimiter, emit_with_options};

#[cfg(feature = "reader-ast")]
mod read {
    use super::{BOM, DELIMITER, LINE_ENDING, QUOTED};
    use crate::{CsvDoc, Delimiter, Diagnostic, LineEnding};
    use rescribe_core::{
        ConversionResult, Document, FidelityWarning, Node, ParseError, ParseOptions, Severity,
        Span, WarningKind,
    };
    use rescribe_std::{node, prop};

    /// Parse comma-separated input into a document.
    pub fn parse(input: &str) -> Result<ConversionResult<Document>, ParseError> {
        parse_with_delimiter(input, Delimiter::COMMA)
    }

    /// Parse comma-separated input with options.
    pub fn parse_with_options(
        input: &str,
        _options: &ParseOptions,
    ) -> Result<ConversionResult<Document>, ParseError> {
        parse(input)
    }

    /// Like [`parse`], for input using another delimiter.
    pub fn parse_with_delimiter(
        input: &str,
        delimiter: Delimiter,
    ) -> Result<ConversionResult<Document>, ParseError> {
        let (doc, diagnostics) = crate::parse_with_delimiter(input, delimiter);
        let document = Document::new().with_content(Node::new(node::DOCUMENT).child(table(doc)));
        let warnings = diagnostics.into_iter().map(warning).collect();
        Ok(ConversionResult::with_warnings(document, warnings))
    }

    fn warning(diagnostic: Diagnostic) -> FidelityWarning {
        FidelityWarning::new(
            Severity::Minor,
            WarningKind::Simplified(diagnostic.code.to_string()),
            diagnostic.message,
        )
        .at(Span {
            start: diagnostic.span.start,
            end: diagnostic.span.end,
        })
    }

    fn table(doc: CsvDoc) -> Node {
        let mut table = Node::new(node::TABLE);
        if doc.delimiter != Delimiter::default() {
            let delimiter = char::from(doc.delimiter.as_byte()).to_string();
            table = table.prop(DELIMITER, delimiter);
        }
        if doc.bom {
            table = table.prop(BOM, true);
        }
        let header = doc.rows.iter().position(|row| !row.cells.is_empty());
        table.children(doc.rows.into_iter().enumerate().map(|(i, row)| {
            let kind = if Some(i) == header {
                node::TABLE_HEADER
            } else {
                node::TABLE_CELL
            };
            let mut row_node = Node::new(node::TABLE_ROW);
            if let Some(name) = line_ending_name(row.line_ending) {
                row_node = row_node.prop(LINE_ENDING, name);
            }
            row_node.children(row.cells.into_iter().map(|cell| {
                let mut cell_node = Node::new(kind);
                if cell.quoted || cell.value.contains('"') {
                    cell_node = cell_node.prop(QUOTED, cell.quoted);
                }
                cell_node.child(Node::new(node::TEXT).prop(prop::CONTENT, cell.value))
            }))
        }))
    }

    fn line_ending_name(ending: LineEnding) -> Option<&'static str> {
        match ending {
            LineEnding::Lf => None,
            LineEnding::CrLf => Some("crlf"),
            LineEnding::Cr => Some("cr"),
            LineEnding::None => Some("none"),
        }
    }
}

#[cfg(feature = "writer-builder")]
mod write {
    use super::{BOM, DELIMITER, LINE_ENDING, QUOTED};
    use crate::{Cell, CsvDoc, Delimiter, LineEnding, Row, Span};
    use rescribe_core::{
        ConversionResult, Document, EmitError, EmitOptions, FidelityWarning, Node, PropValue,
        Severity, WarningKind,
    };
    use rescribe_std::{node, prop};
    use std::collections::BTreeSet;

    /// Emit a document to CSV, with the delimiter it was read with or commas.
    pub fn emit(doc: &Document) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        Ok(write(doc, None))
    }

    /// Emit a document to CSV with options.
    pub fn emit_with_options(
        doc: &Document,
        _options: &EmitOptions,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        emit(doc)
    }

    /// Emit a document to CSV with the given delimiter.
    pub fn emit_with_delimiter(
        doc: &Document,
        delimiter: Delimiter,
    ) -> Result<ConversionResult<Vec<u8>>, EmitError> {
        Ok(write(doc, Some(delimiter)))
    }

    fn write(doc: &Document, delimiter: Option<Delimiter>) -> ConversionResult<Vec<u8>> {
        let mut translator = Translator::default();
        let mut keys: Vec<_> = doc.metadata.iter().map(|(key, _)| key).collect();
        keys.sort();
        for key in keys {
            translator.lost_property(node::DOCUMENT, key, Severity::Minor);
        }
        let output = match translator.find_table(&doc.content) {
            Some(table) => {
                let mut csv = translator.csv_doc(table);
                csv.delimiter = delimiter.unwrap_or(csv.delimiter);
                crate::emit(&csv).into_bytes()
            }
            None => Vec::new(),
        };
        ConversionResult::with_warnings(output, translator.warnings)
    }

    #[derive(Default)]
    struct Translator {
        warnings: Vec<FidelityWarning>,
        /// Kind and property of each loss already reported: a table repeats
        /// the same few on every cell.
        reported: BTreeSet<(String, String)>,
    }

    impl Translator {
        /// The first table. Everything else that holds content is reported as
        /// lost.
        fn find_table<'a>(&mut self, root: &'a Node) -> Option<&'a Node> {
            let mut found = None;
            let mut stack = vec![root];
            while let Some(node) = stack.pop() {
                if node.kind.as_str() == node::TABLE && found.is_none() {
                    found = Some(node);
                } else if node.children.is_empty() && node.kind.as_str() != node::DOCUMENT {
                    self.lost(node, "CSV holds one table; content outside it");
                } else {
                    stack.extend(node.children.iter().rev());
                }
            }
            found
        }

        fn csv_doc(&mut self, table: &Node) -> CsvDoc {
            self.lost_properties(table, &[DELIMITER, BOM]);
            let delimiter = table
                .props
                .get_str(DELIMITER)
                .and_then(|d| match d.as_bytes() {
                    [byte] => Delimiter::new(*byte),
                    _ => None,
                })
                .unwrap_or_default();
            let mut rows = Vec::new();
            let mut has_header = false;
            let mut stack: Vec<&Node> = table.children.iter().rev().collect();
            while let Some(node) = stack.pop() {
                match node.kind.as_str() {
                    node::TABLE_ROW => {
                        self.lost_properties(node, &[LINE_ENDING]);
                        if !node.children.is_empty() {
                            self.check_header(node, !std::mem::replace(&mut has_header, true));
                        }
                        rows.push(Row {
                            cells: node.children.iter().map(|n| self.cell(n)).collect(),
                            line_ending: match node.props.get_str(LINE_ENDING) {
                                Some("crlf") => LineEnding::CrLf,
                                Some("cr") => LineEnding::Cr,
                                Some("none") => LineEnding::None,
                                _ => LineEnding::Lf,
                            },
                            span: Span::NONE,
                        });
                    }
                    node::TABLE_HEAD | node::TABLE_BODY | node::TABLE_FOOT => {
                        self.lost_properties(node, &[]);
                        stack.extend(node.children.iter().rev());
                    }
                    _ => self.lost(node, "CSV has no equivalent for table part"),
                }
            }
            CsvDoc {
                rows,
                delimiter,
                bom: table.props.get_bool(BOM).unwrap_or(false),
                span: Span::NONE,
            }
        }

        /// The first row reads back as the header, whatever it is here.
        fn check_header(&mut self, row: &Node, is_first: bool) {
            let is_header = |cell: &Node| cell.kind.as_str() == node::TABLE_HEADER;
            if row.children.iter().any(|cell| is_header(cell) != is_first)
                && self
                    .reported
                    .insert((node::TABLE_HEADER.to_string(), String::new()))
            {
                self.warnings.push(FidelityWarning::new(
                    Severity::Minor,
                    WarningKind::Simplified(node::TABLE_HEADER.to_string()),
                    "CSV does not mark header cells: the first row is taken as the header",
                ));
            }
        }

        /// Blocks within a cell are separated by line breaks.
        fn cell(&mut self, cell: &Node) -> Cell {
            self.lost_properties(cell, &[QUOTED]);
            enum Visit<'a> {
                Node(&'a Node),
                EndBlock,
            }
            let mut text = String::new();
            let mut at_block_edge = false;
            let mut stack: Vec<Visit> = cell.children.iter().rev().map(Visit::Node).collect();
            while let Some(visit) = stack.pop() {
                let Visit::Node(node) = visit else {
                    at_block_edge = true;
                    continue;
                };
                let kind = node.kind.as_str();
                if is_block(kind) {
                    at_block_edge = true;
                    stack.push(Visit::EndBlock);
                }
                let content = match (kind, node.props.get_str(prop::CONTENT)) {
                    (node::TEXT, content) => content.unwrap_or_default(),
                    (node::LINE_BREAK, _) => "\n",
                    (node::SOFT_BREAK, _) => " ",
                    (node::PARAGRAPH, None) => "",
                    (_, Some(content)) => {
                        self.simplified(node);
                        content
                    }
                    _ if node.children.is_empty() => {
                        self.lost(node, "CSV cells hold only text");
                        continue;
                    }
                    _ => {
                        self.simplified(node);
                        ""
                    }
                };
                self.lost_properties(node, &[prop::CONTENT]);
                if !content.is_empty() {
                    if std::mem::take(&mut at_block_edge) && !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(content);
                }
                stack.extend(node.children.iter().rev().map(Visit::Node));
            }
            // `Cell::new` would also quote commas, whatever the delimiter. `Writer`
            // quotes the delimiter in use.
            let quoted = cell.props.get_bool(QUOTED);
            Cell {
                quoted: quoted.unwrap_or_else(|| text.contains('"')),
                ..Cell::new(text)
            }
        }

        fn lost(&mut self, node: &Node, reason: &str) {
            let kind = node.kind.as_str();
            self.warnings.push(FidelityWarning::new(
                Severity::Major,
                WarningKind::UnsupportedNode(kind.to_string()),
                format!("{reason}: dropped `{kind}`"),
            ));
        }

        fn simplified(&mut self, node: &Node) {
            let kind = node.kind.as_str();
            self.warnings.push(FidelityWarning::new(
                Severity::Minor,
                WarningKind::Simplified(kind.to_string()),
                format!("CSV cells hold only text: `{kind}` was reduced to its text"),
            ));
        }

        /// Report every property of `node` except those in `written`.
        fn lost_properties(&mut self, node: &Node, written: &[&str]) {
            let mut props: Vec<_> = node.props.iter().collect();
            props.sort_by_key(|(key, _)| *key);
            for (key, value) in props {
                let is_span = matches!(key.as_str(), prop::COLSPAN | prop::ROWSPAN);
                if written.contains(&key.as_str()) || (is_span && *value == PropValue::Int(1)) {
                    continue;
                }
                // The cells after a spanning cell end up in other columns.
                let severity = if is_span {
                    Severity::Major
                } else {
                    Severity::Minor
                };
                self.lost_property(node.kind.as_str(), key, severity);
            }
        }

        fn lost_property(&mut self, kind: &str, key: &str, severity: Severity) {
            if self.reported.insert((kind.to_string(), key.to_string())) {
                self.warnings.push(FidelityWarning::new(
                    severity,
                    WarningKind::UnsupportedProperty(key.to_string()),
                    format!("CSV has no `{key}` on `{kind}`"),
                ));
            }
        }
    }

    fn is_block(kind: &str) -> bool {
        matches!(
            kind,
            node::PARAGRAPH
                | node::HEADING
                | node::CODE_BLOCK
                | node::BLOCKQUOTE
                | node::LIST
                | node::LIST_ITEM
                | node::TABLE
                | node::TABLE_ROW
                | node::TABLE_CELL
                | node::TABLE_HEADER
                | node::FIGURE
                | node::CAPTION
                | node::HORIZONTAL_RULE
                | node::DIV
                | node::RAW_BLOCK
                | node::DEFINITION_LIST
                | node::DEFINITION_TERM
                | node::DEFINITION_DESC
        )
    }
}

#[cfg(all(test, feature = "reader-ast", feature = "writer-builder"))]
mod tests {
    use super::*;
    use crate::Delimiter;
    use rescribe_core::{Document, FidelityWarning, Node, WarningKind};
    use rescribe_std::{node, prop};

    fn text(s: &str) -> Node {
        Node::new(node::TEXT).prop(prop::CONTENT, s)
    }

    /// A one-cell table.
    fn table(cell: Node) -> Node {
        Node::new(node::TABLE).child(Node::new(node::TABLE_ROW).child(cell))
    }

    fn names(warnings: &[FidelityWarning]) -> Vec<&str> {
        warnings
            .iter()
            .map(|w| match &w.kind {
                WarningKind::Simplified(name) | WarningKind::UnsupportedProperty(name) => name,
                other => panic!("unexpected {other:?}"),
            })
            .map(String::as_str)
            .collect()
    }

    fn emit_nodes(nodes: Vec<Node>) -> (String, Vec<FidelityWarning>) {
        let doc = Document::new().with_content(Node::new(node::DOCUMENT).children(nodes));
        let output = emit(&doc).unwrap();
        (String::from_utf8(output.value).unwrap(), output.warnings)
    }

    #[test]
    fn documents_round_trip_through_the_ir() {
        for input in [
            "a,b\r\n1,\"2\"\r\n",
            "\u{feff}a\n\n\"\"",
            " \"x\" ,a\"b\n",
            "a,\"x\ny\"\r",
        ] {
            let doc = parse(input).unwrap().value;
            let output = emit(&doc).unwrap();
            assert_eq!(String::from_utf8(output.value).unwrap(), input);
            assert!(output.warnings.is_empty());
        }
    }

    #[test]
    fn diagnostics_become_warnings() {
        let warnings = parse("a,b\n\"open").unwrap().warnings;
        assert_eq!(
            names(&warnings),
            ["csv::unclosed-quote", "csv::field-count"]
        );
    }

    #[test]
    fn the_caller_chooses_the_delimiter() {
        let doc = parse_with_delimiter("a;1,5\n", Delimiter::SEMICOLON)
            .unwrap()
            .value;
        assert_eq!(doc.content.children[0].children[0].children.len(), 2);
        assert_eq!(emit(&doc).unwrap().value, b"a;1,5\n");
        let commas = emit_with_delimiter(&doc, Delimiter::COMMA).unwrap();
        assert_eq!(commas.value, b"a,\"1,5\"\n");
    }

    #[test]
    fn content_outside_the_table_is_reported() {
        let (output, warnings) = emit_nodes(vec![
            Node::new(node::PARAGRAPH).child(text("intro")),
            table(Node::new(node::TABLE_HEADER).child(text("x"))),
        ]);
        assert_eq!(output, "x\n");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn lost_properties_are_reported_once() {
        let cell = || {
            Node::new(node::TABLE_HEADER)
                .prop(prop::COLSPAN, 2)
                .prop(prop::ROWSPAN, 1)
                .prop(prop::ALIGN, "left")
                .child(text("x"))
        };
        let row = Node::new(node::TABLE_ROW).children([cell(), cell()]);
        let mut doc = Document::new()
            .with_content(Node::new(node::DOCUMENT).child(Node::new(node::TABLE).child(row)));
        doc.metadata.set(prop::TITLE, "T");
        let warnings = emit(&doc).unwrap().warnings;
        assert_eq!(names(&warnings), [prop::TITLE, prop::ALIGN, prop::COLSPAN]);
    }

    #[test]
    fn lost_properties_inside_a_cell_are_reported() {
        let paragraph = Node::new(node::PARAGRAPH)
            .prop("style:align", "center")
            .child(text("x"));
        let (output, warnings) =
            emit_nodes(vec![table(Node::new(node::TABLE_HEADER).child(paragraph))]);
        assert_eq!(output, "x\n");
        assert_eq!(names(&warnings), ["style:align"]);
    }

    #[test]
    fn blocks_in_a_cell_are_separated() {
        let item = |s: &str| Node::new(node::LIST_ITEM).child(text(s));
        let cell = Node::new(node::TABLE_HEADER).children([
            Node::new(node::PARAGRAPH).children([text("a"), text("b")]),
            Node::new(node::LIST).children([item("one"), item("two")]),
            Node::new(node::CODE_BLOCK).prop(prop::CONTENT, "c"),
            text("d"),
        ]);
        let (output, _) = emit_nodes(vec![table(cell)]);
        assert_eq!(output, "\"ab\none\ntwo\nc\nd\"\n");
    }
}
