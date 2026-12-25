//! RIS written from what the readers of the other bibliography formats make.
#![cfg(all(feature = "rescribe", feature = "writer-builder"))]

use rescribe_core::{ConversionResult, Document, FidelityWarning, ParseError, WarningKind};

type Parsed = Result<ConversionResult<Document>, ParseError>;

/// The lines between `TY` and `ER` of the one record, its type, and what the
/// RIS writer warned about.
#[track_caller]
fn record(parsed: Parsed) -> (String, Vec<String>, Vec<String>) {
    let output = ris::rescribe::emit(&parsed.unwrap().value).unwrap();
    let text = String::from_utf8(output.value).unwrap();
    let mut lines = text.lines().map(str::to_string);
    let entry_type = lines.next().unwrap().replace("TY  - ", "");
    let lines: Vec<_> = lines.take_while(|line| !line.starts_with("ER")).collect();
    assert_eq!(text.matches("ER  - ").count(), 1, "{text}");
    (
        entry_type,
        lines,
        output.warnings.iter().map(name).collect(),
    )
}

fn name(warning: &FidelityWarning) -> String {
    match &warning.kind {
        WarningKind::Simplified(name)
        | WarningKind::UnsupportedProperty(name)
        | WarningKind::UnsupportedNode(name) => name.clone(),
        other => panic!("unexpected {other:?}"),
    }
}

fn bibtex(input: &str) -> Parsed {
    rescribe_fmt_bibtex::parse(input)
}

fn csl(input: &str) -> Parsed {
    rescribe_fmt_csl_json::parse(input)
}

fn endnote(record: &str) -> Parsed {
    let input = format!("<xml><records><record>{record}</record></records></xml>");
    endnotexml_fmt::rescribe::parse(&input)
}

fn jats(reference: &str) -> Parsed {
    jats_fmt::rescribe::parse(&format!(
        "<article><back><ref-list><ref id=\"R1\">{reference}</ref></ref-list></back></article>"
    ))
}

fn docbook(entry: &str) -> Parsed {
    docbook_fmt::rescribe::parse(&format!(
        "<article xmlns=\"http://docbook.org/ns/docbook\" version=\"5.0\"><bibliography>\
         <biblioentry xml:id=\"d1\">{entry}</biblioentry></bibliography></article>"
    ))
}

fn tei(entry: &str) -> Parsed {
    tei_fmt::rescribe::parse(&format!(
        "<TEI xmlns=\"http://www.tei-c.org/ns/1.0\"><text><back><listBibl>\
         <biblStruct xml:id=\"t1\">{entry}</biblStruct></listBibl></back></text></TEI>"
    ))
}

#[test]
fn bibtex_names_keep_their_parts() {
    let names = "hooks, bell and boyd, danah and van Gogh, Vincent and Ludwig van Beethoven \
                 and King, Jr., Martin Luther and Smith, Esq., John and Plato";
    let (_, lines, warnings) = record(bibtex(&format!("@book{{k, author = {{{names}}}}}")));
    assert_eq!(
        lines,
        [
            "ID  - k",
            "AU  - hooks, bell",
            "AU  - boyd, danah",
            "AU  - van Gogh, Vincent",
            "AU  - van Beethoven, Ludwig",
            "AU  - King, Martin Luther, Jr.",
            "AU  - Smith, John, Esq.",
            "AU  - Plato",
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn bibtex_fields_are_mapped() {
    let (entry_type, lines, warnings) = record(bibtex(
        "@inproceedings{k, title = {T}, booktitle = {Proc}, doi = {10.1/x}, isbn = {978}, \
         url = {http://a}, pages = {1--10}, date = {2020-03-15}, abstract = {A}, \
         keywords = {one, two}, institution = {Uni}, howpublished = {Online}}",
    ));
    assert_eq!(entry_type, "CONF");
    for line in [
        "PY  - 2020",
        "DA  - 2020/03/15",
        "ID  - k",
        "TI  - T",
        "T2  - Proc",
        "DO  - 10.1/x",
        "SN  - 978",
        "UR  - http://a",
        "SP  - 1",
        "EP  - 10",
        "AB  - A",
        "KW  - one",
        "KW  - two",
        "PB  - Uni",
        "N1  - howpublished: Online",
    ] {
        assert!(lines.iter().any(|l| l == line), "{line}: {lines:?}");
    }
    assert_eq!(lines.len(), 15);
    assert_eq!(warnings, ["howpublished"]);
}

#[test]
fn an_uncertain_bibtex_date_is_reported() {
    let (_, lines, warnings) = record(bibtex("@book{k, date = {2020?}}"));
    assert_eq!(lines, ["PY  - 2020", "ID  - k"]);
    assert_eq!(warnings, ["bibtex:date-uncertain", "bibtex:raw-date"]);
}

#[test]
fn csl_items_are_mapped() {
    let (entry_type, lines, warnings) = record(csl(
        r#"[{"id": "k", "type": "legislation", "title": "T", "keyword": "a; b, c",
            "container-title": "C", "publisher": "P", "page": "3-7", "number-of-volumes": 2,
            "author": [{"family": "Doe", "given": "Jane"}, {"literal": "ACME"}, {"given": "Cher"}],
            "issued": {"date-parts": [[2020, 3]]}}]"#,
    ));
    assert_eq!(entry_type, "STAT");
    let mut sorted = lines.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        [
            "AU  - ACME",
            "AU  - Cher",
            "AU  - Doe, Jane",
            "DA  - 2020/03",
            "EP  - 7",
            "ID  - k",
            "KW  - a",
            "KW  - b, c",
            "NV  - 2",
            "PB  - P",
            "PY  - 2020",
            "SP  - 3",
            "T2  - C",
            "TI  - T",
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_csl_type_without_a_ris_type_is_reported() {
    let (entry_type, _, warnings) = record(csl(r#"[{"id": "k", "type": "treaty"}]"#));
    assert_eq!(entry_type, "GEN");
    assert_eq!(warnings, ["treaty"]);
}

#[test]
fn endnote_types_are_mapped() {
    for (ref_type, expected) in [
        (
            r#"<ref-type name="Film or Broadcast">21</ref-type>"#,
            "MPCT",
        ),
        (r#"<ref-type name="Artwork">2</ref-type>"#, "ART"),
        (r#"<ref-type name="Statute">31</ref-type>"#, "STAT"),
        (r#"<ref-type name="Standard">58</ref-type>"#, "STAND"),
        (r#"<ref-type name="Encyclopedia">53</ref-type>"#, "ENCYC"),
        (
            r#"<ref-type name="Government Document">46</ref-type>"#,
            "GOVDOC",
        ),
        (
            r#"<ref-type name="Electronic Book Section">60</ref-type>"#,
            "ECHAP",
        ),
        (r#"<ref-type name="Blog">56</ref-type>"#, "BLOG"),
        ("<ref-type>17</ref-type>", "JOUR"),
    ] {
        let (entry_type, _, warnings) = record(endnote(ref_type));
        assert_eq!(entry_type, expected);
        assert!(warnings.is_empty(), "{ref_type}: {warnings:?}");
    }
    let (entry_type, _, warnings) = record(endnote("<ref-type>99</ref-type>"));
    assert_eq!(
        (entry_type.as_str(), &warnings[..]),
        ("GEN", &["99".to_string()][..])
    );
}

#[test]
fn endnote_fields_are_mapped() {
    let (_, lines, warnings) = record(endnote(
        "<rec-number>7</rec-number><ref-type name=\"Book\">6</ref-type><contributors>\
         <authors><author>Doe, Jane</author></authors>\
         <secondary-authors><author>Ed, A</author></secondary-authors>\
         <tertiary-authors><author>Ter, B</author></tertiary-authors>\
         <subsidiary-authors><author>Sub, C</author></subsidiary-authors></contributors>\
         <auth-address>Addr</auth-address><titles><title>T</title></titles>\
         <num-vols>3</num-vols><section>4</section><keywords><keyword>a, b</keyword></keywords>\
         <dates><year>in press</year></dates><work-type>W</work-type><custom1>c1</custom1>\
         <custom7>c7</custom7><remote-database-name>Db</remote-database-name>",
    ));
    let mut lines = lines;
    lines.sort();
    assert_eq!(
        lines,
        [
            "A2  - Ed, A",
            "A3  - Ter, B",
            "A4  - Sub, C",
            "AD  - Addr",
            "AU  - Doe, Jane",
            "C1  - c1",
            "C7  - c7",
            "DB  - Db",
            "ID  - 7",
            "KW  - a, b",
            "M3  - W",
            "NV  - 3",
            "PY  - in press",
            "SE  - 4",
            "TI  - T",
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_jats_mixed_citation_has_one_date() {
    let (entry_type, lines, warnings) = record(jats(
        "<mixed-citation publication-type=\"journal\"><string-name><surname>Doe</surname>, \
         <given-names>Jane</given-names></string-name>. <article-title>A</article-title>. \
         <source>J</source>. <year>2001</year> <month>Nov</month> <day>5</day>;\
         <volume>3</volume>. <uri>http://a</uri></mixed-citation>",
    ));
    assert_eq!(entry_type, "JOUR");
    assert_eq!(
        lines,
        [
            "PY  - 2001",
            "DA  - 2001/11/05",
            "ID  - R1",
            "AU  - Doe, Jane",
            "TI  - A",
            "JO  - J",
            "VL  - 3",
            "UR  - http://a",
        ]
    );
    assert_eq!(warnings, ["punctuation"]);
}

#[test]
fn the_source_of_a_jats_book_is_its_title() {
    let (entry_type, lines, warnings) = record(jats(
        "<element-citation publication-type=\"book\"><name><surname>King</surname>\
         <suffix>Jr.</suffix></name><source>A Book</source></element-citation>",
    ));
    assert_eq!(entry_type, "BOOK");
    assert_eq!(lines, ["ID  - R1", "AU  - King, , Jr.", "TI  - A Book"]);
    assert!(warnings.is_empty(), "{warnings:?}");

    let (entry_type, lines, _) = record(jats(
        "<element-citation publication-type=\"book\"><source>A Book</source>\
         <chapter-title>One</chapter-title></element-citation>",
    ));
    assert_eq!(entry_type, "CHAP");
    assert_eq!(lines, ["ID  - R1", "T2  - A Book", "TI  - One"]);
}

#[test]
fn docbook_entries_are_mapped() {
    let (_, lines, warnings) = record(docbook(
        "<author><personname><honorific>Dr.</honorific><givenname>Jane</givenname>\
         <othername>Q.</othername><surname>Doe</surname></personname></author>\
         <title>T</title><pubdate>2020-03</pubdate><pagenums>iv-x</pagenums>\
         <biblioid class=\"uri\">http://a</biblioid>",
    ));
    assert_eq!(
        lines,
        [
            "PY  - 2020",
            "DA  - 2020/03",
            "ID  - d1",
            "AU  - Doe, Dr. Jane Q.",
            "TI  - T",
            "SP  - iv",
            "EP  - x",
            "UR  - http://a",
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn text_beside_a_name_is_kept() {
    let (_, lines, warnings) = record(docbook(
        "<author><personname><surname>Doe</surname></personname>\
         <affiliation><orgname>Uni</orgname></affiliation></author>",
    ));
    assert_eq!(lines, ["ID  - d1", "AU  - Doe", "N1  - author: Uni"]);
    assert_eq!(warnings, ["author"]);
}

#[test]
fn tei_entries_are_mapped() {
    let (_, lines, warnings) = record(tei(
        "<analytic><author><persName><roleName>Sir</roleName><forename>Jane</forename>\
         <addName>JD</addName><nameLink>van</nameLink><surname>Doe</surname></persName></author>\
         <title>Article</title><idno type=\"DOI\">10.1/x</idno></analytic>\
         <monogr><title>Journal</title><imprint><date when=\"2020-03-15\"/>\
         <biblScope unit=\"page\">1-10</biblScope></imprint></monogr>\
         <series><title>Series</title></series>",
    ));
    assert_eq!(
        lines,
        [
            "PY  - 2020",
            "DA  - 2020/03/15",
            "ID  - t1",
            "AU  - van Doe, Sir Jane JD",
            "TI  - Article",
            "DO  - 10.1/x",
            "T2  - Journal",
            "SP  - 1",
            "EP  - 10",
            "T3  - Series",
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}
