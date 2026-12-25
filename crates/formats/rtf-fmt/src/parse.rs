//! The tree reader.

use crate::ast::{Block, Color, Diagnostic, Font, RtfDoc, Span, TableRow};
use crate::build::{Sink, TreeBuilder};
use crate::lex::next_token;
use crate::machine::Machine;

/// Builds an [`RtfDoc`].
#[derive(Default)]
pub(crate) struct DocBuilder {
    fonts: Vec<Font>,
    colors: Vec<Color>,
    prolog: String,
    tree: TreeBuilder,
}

impl DocBuilder {
    pub(crate) fn finish(self, len: usize) -> RtfDoc {
        RtfDoc {
            blocks: self.tree.finish(),
            font_table: self.fonts,
            color_table: self.colors,
            prolog: self.prolog,
            span: Span::new(0, len),
        }
    }
}

impl Sink for DocBuilder {
    fn start(&mut self, fonts: Vec<Font>, colors: Vec<Color>, prolog: String) {
        self.fonts = fonts;
        self.colors = colors;
        self.prolog = prolog;
    }

    fn start_list(&mut self, ordered: bool, start: usize) {
        self.tree.start_list(ordered, start);
    }

    fn start_item(&mut self) {
        self.tree.start_item();
    }

    fn end_item(&mut self) {
        self.tree.end_item();
    }

    fn end_list(&mut self, end: usize) {
        self.tree.end_list(end);
    }

    fn start_table(&mut self, start: usize) {
        self.tree.start_table(start);
    }

    fn row(&mut self, row: TableRow) {
        self.tree.row(row);
    }

    fn end_table(&mut self, end: usize) {
        self.tree.end_table(end);
    }

    fn block(&mut self, block: Block) {
        self.tree.block(block);
    }

    fn end(&mut self) {}
}

pub(crate) fn parse(input: &[u8]) -> (RtfDoc, Vec<Diagnostic>) {
    let mut machine = Machine::new(DocBuilder::default());
    let mut pos = 0;
    while let Some((token, end)) = next_token(input, pos, true) {
        machine.step(token, &input[pos..end], pos);
        pos = end;
    }
    machine.finish(input.len());
    let (builder, diagnostics) = machine.into_parts();
    (builder.finish(input.len()), diagnostics)
}

/// Parse RTF held in a string. RTF files are ASCII with 8-bit text in a code
/// page the document names, so prefer [`Parse::parse`] on the file's bytes.
///
/// [`Parse::parse`]: rescribe_format_api::Parse::parse
pub fn parse_str(input: &str) -> (RtfDoc, Vec<Diagnostic>) {
    parse(input.as_bytes())
}

/// Inputs covering every part of the parser, for tests of properties that hold
/// for all input.
#[cfg(test)]
#[rustfmt::skip]
pub(crate) const SAMPLES: &[&str] = &[
    "",
    "plain",
    r"{\rtf1 a\par\par b}",
    r"{\rtf1\ansi\deff0{\fonttbl{\f0 Times;}{\f1\fmodern Courier;}}{\colortbl;\red255\green0\blue0;}{\stylesheet{\s0 Normal;}}{\info{\title T}}\paperw12240 \pard\qc\li720 {\b a}{\b b} \f1\cf1 c\par}",
    r"{\rtf1{\b a {\i b}} {\i c {\b d}}\ul e\uldb f\ulnone\strike g\striked1 h\par}",
    r"{\rtf1{\dn3 x}\up6 y\up0{\caps z}\f9 u\cf7 v\plain w\lang1036 x\par}",
    r"{\rtf1\u233?\u-10179?\u-8704?\u-10179?x\uc2\u8364\'80\'80 y\uc0\u8364 z\'e9\~\-\_\emdash\par}",
    r"{\rtf1\trowd\cellx100\cellx200\pard\intbl a\par b\cell\pard\intbl\cell\row\trowd\cellx100 c\cell\row\pard d\par}",
    r"{\rtf1 a\cell b\row c\par\trowd\cellx9 d\par\trowd\cellx8}",
    r"{\rtf1\pard{\*\pn\pnlvlblt{\pntxtb\'b7}}\li720 a\par b\par\pard c\par}",
    r"{\rtf1{\*\listtable{\list{\listlevel\levelnfc0}{\listlevel\levelnfc23}\listid5}}{\*\listoverridetable{\listoverride\listid5\ls1}}\pard\ls1\ilvl0{\listtext 1.\tab}a\par\ilvl1 b\par\ilvl0 c\par}",
    r#"{\rtf1 a{\field{\*\fldinst HYPERLINK "http://x/"}{\fldrslt {\ul b}\par c}}d{\field{\*\fldinst PAGE}}{\field\flddirty{\*\fldinst DATE}{\fldrslt 1\par 2}}e\par}"#,
    r"{\rtf1 a{\b{\super\chftn}{\footnote\pard\plain n\par m}}b{\footnote\ftnalt e}\par}",
    r"{\rtf1{\shp{\*\shpinst\shpleft10\shptop20\shpright110\shpbottom220\shpz1\shpwr3{\sp{\sn shapeType}{\sv 202}}{\shptxt\pard t\par}}{\shprslt{\*\do x}}}\par}",
    r"{\rtf1{\pict\pngblip 89 50}{\*\bkmkstart m}x{\*\bkmkend m}\page y\par\sect\sectd z\par{\*\bkmkend q}}",
    r"{\rtf1\pard\brdrb\brdrs\brdrw10\li5\tqr\tx720\outlinelevel1 h\par\pard\outlinelevel9 p\foo3 q\par}",
    r"{\rtf1 {\b x}} tail}{",
    r"{\rtf1 a{\*{\x}\y b{\upr{c}{\*\ud{d}}}{\upr{e}}\'zz\*\:\",
    r"{\rtf1 a\bin3 {}}b{\pict\bin2 }{c}\par}",
    "{\\rtf1 line\\\nnext\\par\n}\0\0",
    r"{\rtf1\ltrch\loch\af1\hich\af2\dbch\af3\loch\f0 a{\rtlch\fcs1\af5 b\ltrch\fcs0 c}\fcs0\af1\fcs1 d\par}",
    r"{\rtf1\trowd\cellx9\pard\intbl x\par\pard\intbl\itap2\qr a\nestcell\pard\intbl\itap3 b\nestcell{\*\nesttableprops\trowd\cellx3\nestrow}\pard\intbl\itap2\ql c\nestcell{{\*\nesttableprops\trowd \trgaph5\clbrdrt\brdrs\cellx5\cellx7\nestrow}{\nonesttables\par }}\pard\intbl\itap1\cell\row}",
    r"{\rtf1\pard\intbl\itap2 a\par b\cell\row\pard c{\*\nesttableprops\trowd\cellx5\nestrow}\nestrow\par}",
    r"{\rtf1\pgbrdrt\brdrs\brdrw15\pard x\pgbrdrb\brdrdb\par\pard\brdrb\brdrs y\par}",
    r"{\rtf1 {\foo a} b{\bar2}{\b c\baz d}{\f1 e}\qux f{\ptabldot\pindtabqr}{\shpgrp{\shp x}}\b g\qux h\par}",
    r"{\rtf1\ansi\deff0{\fonttbl{\f0\fcharset0 SimSun;}{\f1\fcharset134 SimSun;}{\f2\fcharset130 \'88\'61;}{\f3\fcharset2 Wingdings;}}\f1\'c4\'e3{\f2\'88\'61\'88}\f3\'fc\f1\'ff\f0\'e9\par}",
    r"{\rtf1\ansi\ansicpg57002 a\'a4\par}",
    r"{\rtf1{\colortbl;\red1\green2\blue3;\red9\green9\blue9;}{\cb1 a}{\chcbpat1 b}{\cb1\chshdng500\chcbpat2 c}{\highlight2\deleted d}\par}",
    r"{\rtf1\trowd\trhdr\clmgf\cellx1\clmrg\cellx2\clvmgf\cellx3\pard\intbl a\cell\cell b\cell\row\trowd\cellx1\cellx2\clvmrg\cellx3\pard\intbl c\cell d\cell\pard\intbl\ql\cell\row}",
    r"{\rtf1\pard\pnrstart0\pnrxst0\pnrxst5\pnrxst0\pnrstop4\pnrstart1\pnrrgb1\pnrstop9\tscfirstrow\li5 a\par}",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Align, Block, Inline, TableCell, UnderlineKind};
    use rescribe_format_api::Emit;

    fn doc(input: &str) -> RtfDoc {
        parse(input.as_bytes()).0
    }

    /// The content of the only paragraph, without spans.
    fn inlines(body: &str) -> Vec<Inline> {
        let doc = doc(&format!("{{\\rtf1 {body}\\par}}")).strip_spans();
        match &doc.blocks[..] {
            [Block::Paragraph { inlines, .. }] => inlines.clone(),
            other => panic!("expected one paragraph: {other:?}"),
        }
    }

    fn text(s: &str) -> Inline {
        Inline::Text {
            text: s.into(),
            span: Span::NONE,
        }
    }

    #[test]
    fn round_trip() {
        for input in SAMPLES {
            let first = doc(input).strip_spans();
            let emitted = String::from_utf8(first.emit()).unwrap();
            assert!(emitted.is_ascii());
            assert_eq!(doc(&emitted).strip_spans(), first, "{input}\n{emitted}");
        }
    }

    #[test]
    fn parsed_trees_are_canonical() {
        for input in SAMPLES {
            let first = doc(input).strip_spans();
            assert_eq!(first.normalize(), first, "{input}");
        }
    }

    #[test]
    fn adjacent_groups_merge() {
        let bold = Inline::Bold {
            children: vec![text("ab")],
            span: Span::NONE,
        };
        assert_eq!(inlines(r"{\b a}{\b b}"), [bold]);
    }

    #[test]
    fn nested_groups_nest() {
        let expected = Inline::Bold {
            children: vec![
                text("a "),
                Inline::Underline {
                    kind: UnderlineKind::Double,
                    children: vec![text("b")],
                    span: Span::NONE,
                },
            ],
            span: Span::NONE,
        };
        assert_eq!(inlines(r"{\b a {\uldb b}}"), [expected]);
    }

    #[test]
    fn unicode_and_fallbacks() {
        assert_eq!(inlines(r"\u-10179?\u-8704?"), [text("😀")]);
        assert_eq!(inlines(r"\uc2\u233\'c3\'a9x"), [text("éx")]);
        assert_eq!(inlines(r"{\uc0\u233}x\u233?y"), [text("éxéy")]);
    }

    #[test]
    fn font_charset_selects_code_page() {
        // Under a document code page that is not 1252.
        let header = r"\ansi\ansicpg1251\deff9{\fonttbl{\f0\fcharset0 A;}{\f1\fcharset204 B;}{\f2\fcharset1 C;}{\f3\fcharset2 D;}}";
        for (number, name, expected) in [
            (0, "A", "Ï"),
            (1, "B", "П"),
            (2, "C", "П"),
            (3, "D", "\u{F0CF}"),
        ] {
            let font = Inline::Font {
                name: name.into(),
                children: vec![text(expected)],
                span: Span::NONE,
            };
            assert_eq!(inlines(&format!(r"{header}\f{number}\'cf")), [font]);
        }
    }

    /// Two fonts of the same name can have different code pages.
    #[test]
    fn undecoded_bytes_keep_their_font() {
        let header = r"\deff0{\fonttbl{\f0\fcharset0 A;}{\f1\fcharset130 A;}}";
        let raw = Inline::Raw {
            rtf: r"{\f1\'88\'61}".into(),
            span: Span::NONE,
        };
        assert_eq!(inlines(&format!(r"{header}\f1\'88\'61")), [raw]);
    }

    #[cfg(feature = "encoding")]
    #[test]
    fn double_byte_text() {
        for (charset, body, expected) in [
            (128, r"\'93\'fa\'96\'7b\'b1", "日本ｱ"),
            // The second byte can be a character that RTF has to escape.
            (128, r"\'95\\x", "表x"),
            (134, r"\'c4\'e3!", "你!"),
            (129, r"\'c7\'d1", "한"),
            (136, r"\'a4\'a4", "中"),
        ] {
            let header = format!(r"{{\fonttbl{{\f0\fcharset{charset} A;}}}}");
            assert_eq!(
                inlines(&format!("{header}{body}")),
                [text(expected)],
                "{body}"
            );
        }
    }

    #[test]
    fn the_last_run_word_says_what_the_text_is() {
        for (body, expected) in [
            (
                r"\loch\f0\hich\af0\dbch\af1 \hich\af4\dbch\af5\loch\f0 x",
                r"\hich\af4\dbch\af5\loch",
            ),
            (r"\ltrch\rtlch\ltrch x", r"\rtlch\ltrch"),
            (r"\fcs0\af1\fcs1 x", r"\fcs0\af1\fcs1"),
        ] {
            let span = Inline::CharSpan {
                char_props: expected.into(),
                children: vec![text("x")],
                span: Span::NONE,
            };
            assert_eq!(inlines(body), [span], "{body}");
        }
    }

    #[test]
    fn notes_do_not_inherit_formatting() {
        let [Inline::Bold { children, .. }] = &inlines(r"{\b T{\footnote \pard note}}")[..] else {
            panic!();
        };
        let Inline::Footnote { content, .. } = &children[1] else {
            panic!("{children:?}");
        };
        let Block::Paragraph { inlines, .. } = &content[0] else {
            panic!("{content:?}");
        };
        assert_eq!(inlines[..], [text("note")]);
    }

    #[test]
    fn unknown_words_stay_in_their_group() {
        let raw = |rtf: &str| Inline::Raw {
            rtf: rtf.into(),
            span: Span::NONE,
        };
        let foo = Inline::CharSpan {
            char_props: r"\foo".into(),
            children: vec![text("a")],
            span: Span::NONE,
        };
        assert_eq!(inlines(r"{\foo a} b"), [foo, text(" b")]);
        assert_eq!(
            inlines(r"x{\foo} b"),
            [text("x"), raw(r"{\foo}"), text(" b")]
        );
        assert_eq!(inlines(r"x\foo b"), [text("x"), raw(r"\foo"), text("b")]);
        let tab = r"{\ptabldot\pindtabqr}";
        assert_eq!(inlines(tab), [raw(tab)]);
        let group = r"{\shpgrp{\shp{\*\shpinst\shpleft0}}}";
        assert_eq!(inlines(group), [raw(group)]);
    }

    #[test]
    fn page_borders_belong_to_the_document() {
        let doc = doc(r"{\rtf1\pgbrdrt\brdrs\brdrw15\notabind\pard x\par}");
        assert_eq!(doc.prolog, r"\pgbrdrt\brdrs\brdrw15\notabind");
        let Block::Paragraph { para_props, .. } = &doc.blocks[0] else {
            panic!();
        };
        assert_eq!(para_props, "");
    }

    #[test]
    fn fallback_of_unicode_characters() {
        // A control word that stands for a character is part of the fallback,
        // one that does something is not.
        assert_eq!(inlines(r"\u8226\bullet x"), [text("•x")]);
        let doc = doc(r"{\rtf1 \u8364\par x\par}");
        assert_eq!(doc.blocks.len(), 2);
    }

    #[test]
    fn nested_tables() {
        let input = r"{\rtf1\trowd\cellx9\pard\intbl\itap2\qr a\nestcell\pard\intbl\itap2\tx5 b\nestcell{\*\nesttableprops\trowd\trgaph7\cellx3\cellx6\nestrow}{\nonesttables\par}\pard\intbl\itap1 c\cell\row}";
        let (doc, diagnostics) = parse(input.as_bytes());
        assert_eq!(diagnostics, []);
        let Block::Table { rows, .. } = &doc.blocks[0] else {
            panic!("{doc:?}");
        };
        let [Block::Table { rows: nested, .. }, Block::Paragraph { .. }] =
            &rows[0].cells[0].blocks[..]
        else {
            panic!("{rows:?}");
        };
        assert_eq!(nested[0].props, r"\trgaph7\cellx3\cellx6");
        let props = |i: usize| match &nested[0].cells[i].blocks[0] {
            Block::Paragraph {
                align, para_props, ..
            } => (*align, para_props.as_str()),
            other => panic!("{other:?}"),
        };
        assert_eq!(props(0), (Align::Right, ""));
        assert_eq!(props(1), (Align::Default, r"\tx5"));
    }

    #[test]
    fn the_last_diagnostic_says_that_there_are_more() {
        let (_, diagnostics) = parse(r"\foo ".repeat(5000).as_bytes());
        let last = diagnostics.last().unwrap();
        assert_eq!(last.code, "too-many-problems");
    }

    #[test]
    fn paragraph_properties_last_until_pard() {
        let doc = doc(r"{\rtf1\pard\qr\li9 a\par b\par\pard c\par}");
        let props: Vec<_> = doc
            .blocks
            .iter()
            .map(|b| match b {
                Block::Paragraph {
                    align, para_props, ..
                } => (*align, para_props.as_str()),
                _ => panic!(),
            })
            .collect();
        let set = (Align::Right, r"\li9");
        assert_eq!(props, [set, set, (Align::Default, "")]);
    }

    #[test]
    fn links_keep_their_target() {
        let link = Inline::Link {
            url: "http://x".into(),
            field: String::new(),
            children: vec![text("y")],
            span: Span::NONE,
        };
        let source = r#"{\field{\*\fldinst HYPERLINK "http://x"}{\fldrslt y}}"#;
        assert_eq!(inlines(source), [link]);
    }

    #[test]
    fn rows_and_cells() {
        let doc = doc(SAMPLES[7]).strip_spans();
        let Block::Table { rows, .. } = &doc.blocks[0] else {
            panic!("{doc:?}");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].props, r"\cellx100\cellx200");
        assert_eq!(rows[0].cells[0].blocks.len(), 2);
        assert_eq!(rows[0].cells[1], TableCell::default());
    }

    #[test]
    fn spans_cover_the_construct() {
        let input = r"{\rtf1 x{\b a {\i b}}\par}";
        let doc = doc(input);
        let Block::Paragraph { inlines, span, .. } = &doc.blocks[0] else {
            panic!();
        };
        let at = |s: Span| &input[s.start..s.end];
        assert_eq!(at(*span), r"x{\b a {\i b}}\par");
        assert_eq!(at(inlines[1].span()), r"{\b a {\i b}}");
        let Inline::Bold { children, .. } = &inlines[1] else {
            panic!();
        };
        assert_eq!(at(children[1].span()), r"{\i b}");
    }

    #[test]
    fn deep_nesting() {
        for open in [
            "{",
            r"{\b ",
            r"{\footnote ",
            r"{\field{\*\fldinst X}{\fldrslt ",
            r"{\shp{\*\shpinst{\shptxt ",
            r"{\*\x{",
        ] {
            let input = format!("{{\\rtf1 {}x", open.repeat(50_000));
            let first = doc(&input);
            let again = parse(&first.emit()).0;
            assert_eq!(again.strip_spans(), first.strip_spans(), "{open}");
        }
    }
}
