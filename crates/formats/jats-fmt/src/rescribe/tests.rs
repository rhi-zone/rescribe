use std::collections::HashMap;

use rescribe_core::{Document, Node, PropValue, Properties, Resource};
use rescribe_std::{node, prop};

use super::{emit, parse, parse_bytes};

fn emitted(document: &Document) -> String {
    String::from_utf8(emit(document).unwrap().value).unwrap()
}

/// Everything after the XML declaration survives a trip through the document model.
#[track_caller]
fn survives(article: &str) {
    let result = parse(article).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let xml = emitted(&result.value);
    let xml = xml.strip_prefix("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    assert_eq!(xml, Some(article));
}

/// `body` survives as the body of an article.
#[track_caller]
fn body_survives(body: &str) {
    survives(&format!(
        "<article xmlns:xlink=\"http://www.w3.org/1999/xlink\"><body>{body}</body></article>"
    ));
}

#[test]
fn blocks_survive() {
    body_survives(
        "<sec id=\"s\" sec-type=\"intro\"><title>T</title><p>a</p><sec><title>U</title></sec></sec>",
    );
    body_survives(
        "<p>a<list list-type=\"order\"><list-item><p>b</p></list-item></list>c <bold>d</bold> <italic>e</italic></p>",
    );
    body_survives(
        "<fig-group><fig><label>F</label><caption><title>T</title><p>c</p></caption><graphic xlink:href=\"u\"><alt-text>x</alt-text></graphic></fig></fig-group>",
    );
    body_survives(
        "<table-wrap><table frame=\"box\"><thead><tr><th>a</th></tr></thead><tbody><tr><td colspan=\"2\">b<p>c</p></td></tr></tbody><tfoot><tr><td>d</td></tr></tfoot></table></table-wrap>",
    );
    body_survives(
        "<def-list><def-item><term>t</term><def><p>a</p></def><def><p>b</p></def></def-item></def-list><hr/>",
    );
    body_survives("<code language=\"rust\">x</code><preformat>a<bold>b</bold></preformat>");
}

#[test]
fn inlines_survive() {
    body_survives(
        "<p>a<fn id=\"f\"><p>n</p></fn> <xref ref-type=\"fig\" rid=\"r\">1</xref> <uri>http://x</uri></p>",
    );
    body_survives(
        "<p>a <disp-formula id=\"e\"><label>1</label><tex-math id=\"m\">x</tex-math></disp-formula> <inline-formula>E=mc<sup>2</sup></inline-formula></p>",
    );
    body_survives(
        "<p>a <monospace>b<italic>c</italic></monospace> <bold>x <p>y</p> z</bold> <private-char/> <x><italic>a</italic> <bold>b</bold></x></p>",
    );
}

#[test]
fn whole_articles_survive() {
    survives(
        "<!DOCTYPE article SYSTEM \"a.dtd\"><article article-type=\"x\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"><front><journal-meta><journal-id>j</journal-id></journal-meta><article-meta><article-id>1</article-id><title-group><article-title>On <italic>E. coli</italic></article-title><alt-title>b</alt-title></title-group><volume>2</volume></article-meta></front><body><p>a</p></body><back><title>End</title><ack><title>Thanks</title><p>b</p></ack><ref-list><title>R</title><ref id=\"r\"><label>1</label><mixed-citation publication-type=\"journal\">A <source>B</source> (<year>2001</year>).</mixed-citation></ref></ref-list></back><sub-article id=\"s\"><front-stub><title-group><article-title>Sub</article-title></title-group></front-stub><body><p>c</p></body></sub-article></article>",
    );
}

#[test]
fn headings_become_nested_sections() {
    let heading = |level: i64, text: &str| {
        Node::new(node::HEADING)
            .prop(prop::LEVEL, level)
            .child(Node::new(node::TEXT).prop(prop::CONTENT, text))
    };
    let paragraph = Node::new(node::PARAGRAPH);
    let document = Document {
        content: Node::new(node::DOCUMENT).children([
            heading(1, "a"),
            paragraph.clone(),
            heading(2, "b"),
            paragraph,
            heading(1, "c"),
        ]),
        resources: Default::default(),
        metadata: Properties::new(),
        source: None,
    };
    assert!(emitted(&document).contains(
        "<body><sec><title>a</title><p/><sec><title>b</title><p/></sec></sec>\
         <sec><title>c</title></sec></body>"
    ));
}

#[test]
fn a_changed_title_is_written_as_changed() {
    let mut document = parse(
        "<article><front><article-meta><title-group><article-title>a <bold>b</bold>\
         </article-title></title-group></article-meta></front></article>",
    )
    .unwrap()
    .value;
    assert_eq!(document.metadata.get_str("title"), Some("a b"));
    assert!(emitted(&document).contains("a <bold>b</bold>"));
    document.metadata.set("title", "c");
    assert!(emitted(&document).contains("<article-title>c</article-title>"));
}

#[test]
fn mathml_is_preferred_among_alternatives() {
    let mathml =
        "<mml:math xmlns:mml=\"http://www.w3.org/1998/Math/MathML\"><mml:mi>E</mml:mi></mml:math>";
    let result = parse(&format!(
        "<article><body><disp-formula><alternatives><tex-math>E</tex-math>{mathml}\
         </alternatives></disp-formula></body></article>"
    ))
    .unwrap();
    let formula = &result.value.content.children[0].children[0];
    assert_eq!(formula.props.get_str("math:source"), Some(mathml));
    assert!(emitted(&result.value).contains(&format!(
        "<alternatives>{mathml}<tex-math>E</tex-math></alternatives>"
    )));
}

#[test]
fn elements_in_both_metas_stay_apart() {
    let article = "<article xmlns:xlink=\"http://www.w3.org/1999/xlink\"><front id=\"f\"><journal-meta><contrib-group><contrib contrib-type=\"editor\"><name><surname>E</surname></name></contrib></contrib-group></journal-meta><article-meta id=\"m\"><title-group id=\"g\"><article-title>T</article-title></title-group><contrib-group><contrib><name><surname>A</surname><given-names>B</given-names></name></contrib></contrib-group><aff>1</aff><contrib-group><contrib><collab>C</collab></contrib></contrib-group><aff>2</aff></article-meta></front><body id=\"b\"><p>a</p></body><back id=\"k\"><ack/></back></article>";
    survives(article);
    let metadata = parse(article).unwrap().value.metadata;
    assert_eq!(metadata.get_str("author"), Some("B A; C"));
    assert_eq!(metadata.get_str("contrib-group"), Some("A B; C"));
    assert_eq!(metadata.get_str("aff"), Some("1; 2"));
}

#[test]
fn changed_metadata_changes_only_its_elements() {
    let mut document = parse(
        "<article><front><article-meta><title-group><article-title>T</article-title></title-group>\
         <contrib-group><contrib contrib-type=\"author\"><string-name>A</string-name></contrib>\
         <contrib contrib-type=\"editor\"><string-name>E</string-name></contrib></contrib-group>\
         <pub-date><year>2001</year></pub-date><volume id=\"v\">1</volume>\
         <history><date><year>2000</year></date></history></article-meta></front></article>",
    )
    .unwrap()
    .value;
    document.metadata.set("author", "B");
    document.metadata.set("volume", "2");
    document.metadata.set("history", "x");
    document.metadata.remove("date");
    document.metadata.remove("pub-date");
    let result = emit(&document).unwrap();
    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    assert!(String::from_utf8(result.value).unwrap().contains(
        "<article-meta><title-group><article-title>T</article-title></title-group>\
         <contrib-group><contrib contrib-type=\"author\"><string-name>B</string-name></contrib>\
         <contrib contrib-type=\"editor\"><string-name>E</string-name></contrib></contrib-group>\
         <volume id=\"v\">2</volume>\
         <history><date><year>2000</year></date></history></article-meta>"
    ));
}

#[test]
fn white_space_that_is_content_survives() {
    body_survives("<p>a<italic> </italic>b <italic>x <sup>2</sup> </italic>c</p>");
    survives(
        "<article xmlns:xlink=\"http://www.w3.org/1999/xlink\"><sub-article><front-stub><aff><institution>MIT</institution> <country>USA</country></aff></front-stub></sub-article></article>",
    );
}

#[test]
fn indentation_is_not_content() {
    let result = parse(
        "<article><body><media>\n <alt-text>a</alt-text>\n <long-desc>b</long-desc>\n</media>\
         </body></article>",
    );
    let media = &result.unwrap().value.content.children[0].children[0];
    assert_eq!(media.children.len(), 2);
}

#[test]
fn definition_items_survive() {
    body_survives(
        "<def-list><def-item id=\"d\"><label>1</label><term>a</term><term>b</term><def><p>c</p></def></def-item><def-item><def><p>d</p></def></def-item></def-list>",
    );
}

/// The `<ref>` survives in a reference list.
#[track_caller]
fn reference_survives(reference: &str) {
    survives(&format!(
        "<article xmlns:xlink=\"http://www.w3.org/1999/xlink\"><back><ref-list>{reference}</ref-list></back></article>"
    ));
}

#[test]
fn references_survive() {
    reference_survives(
        "<ref id=\"r\" content-type=\"c\"><label>1</label><element-citation id=\"e\"><person-group><name><surname>A</surname></name></person-group><person-group person-group-type=\"translator\" id=\"p\"><name><surname>B</surname></name><etal/></person-group><source>S</source><year calendar=\"c\" iso-8601-date=\"2001-05-03\">2001</year><volume>3</volume></element-citation><note><p>n</p></note></ref>",
    );
    reference_survives(
        "<ref><element-citation><source>S</source><month>Nov</month><year>2001</year></element-citation><nlm-citation><source>T</source></nlm-citation></ref>",
    );
    reference_survives(
        "<ref><citation-alternatives id=\"a\"><mixed-citation>A <person-group person-group-type=\"author\"><name><surname>B</surname></name> and <name><surname>C</surname></name></person-group>, <year>2001</year></mixed-citation><element-citation><year>2001</year></element-citation></citation-alternatives></ref>",
    );
    reference_survives("<ref><note><p>n</p></note></ref>");
}

#[test]
fn a_changed_citation_date_is_written() {
    let mut document = parse(
        "<article><back><ref-list><ref><element-citation><month>Nov</month><year>2001</year>\
         </element-citation></ref></ref-list></back></article>",
    )
    .unwrap()
    .value;
    let entry = &mut document.content.children[0].children[0].children[0];
    let date = HashMap::from([("year".to_string(), PropValue::Int(2002))]);
    entry.props.set(prop::DATE, PropValue::Map(date));
    assert!(
        emitted(&document).contains(
            "<element-citation><year iso-8601-date=\"2002\">2002</year></element-citation>"
        )
    );
}

#[test]
fn unresolved_references_in_attributes_survive() {
    let article = "<article xmlns:xlink=\"http://www.w3.org/1999/xlink\"><body><p id=\"&i;\"><ext-link xlink:href=\"&b;/x?a&amp;b\">a</ext-link></p></body></article>";
    let result = parse(article).unwrap();
    assert_eq!(result.warnings.len(), 2);
    assert!(emitted(&result.value).ends_with(article));
}

#[test]
fn comments_and_instructions_survive() {
    survives(
        "<!-- a --><?b c?><!DOCTYPE article><!-- d --><article xmlns:xlink=\"http://www.w3.org/1999/xlink\"><!-- e --><body><!-- f --><p>g<?h?></p><list list-type=\"bullet\"><!-- i --><list-item><p>j</p></list-item></list><disp-formula><!-- k --><tex-math>l</tex-math></disp-formula><code>m<!-- n --></code></body></article><!-- o -->",
    );
    let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
    let document = parse(&format!("{xml}<article/>")).unwrap().value;
    assert!(emitted(&document).starts_with(xml));
}

#[test]
fn mathml_survives() {
    let mathml =
        "<mml:math xmlns:mml=\"http://www.w3.org/1998/Math/MathML\"><mml:mi>E</mml:mi></mml:math>";
    body_survives(&format!(
        "<disp-formula>{mathml}</disp-formula><p>a <inline-formula>{mathml}</inline-formula> {mathml}</p>"
    ));
}

#[test]
fn mathml_gets_the_namespace_that_the_root_declares() {
    let article = "<article xmlns:mml=\"http://www.w3.org/1998/Math/MathML\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"><body><disp-formula><mml:math><mml:mi>E</mml:mi></mml:math></disp-formula></body></article>";
    survives(article);
    let document = parse(article).unwrap().value;
    assert_eq!(
        document.content.children[0].children[0]
            .props
            .get_str("math:source"),
        Some(
            "<mml:math xmlns:mml=\"http://www.w3.org/1998/Math/MathML\"><mml:mi>E</mml:mi></mml:math>"
        )
    );
}

fn document(children: impl IntoIterator<Item = Node>) -> Document {
    Document {
        content: Node::new(node::DOCUMENT).children(children),
        resources: Default::default(),
        metadata: Properties::new(),
        source: None,
    }
}

#[test]
fn an_empty_document_is_an_empty_article() {
    assert_eq!(
        emitted(&document([])),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><article article-type=\"research-article\" \
         xmlns:xlink=\"http://www.w3.org/1999/xlink\"><body/></article>"
    );
}

#[test]
fn metadata_from_other_formats_is_written() {
    let mut document = document([]);
    for (key, value) in [
        ("title", "T"),
        ("author", "Jane Doe"),
        ("date", "2024-01-15"),
        ("keywords", "a, b"),
        ("abstract", "x"),
        ("author_raw", "<author>Jane Doe</author>"),
    ] {
        document.metadata.set(key, value);
    }
    let result = emit(&document).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let xml = String::from_utf8(result.value).unwrap();
    assert!(
        xml.contains(
            "<front><article-meta><title-group><article-title>T</article-title></title-group>\
             <contrib-group><contrib contrib-type=\"author\"><string-name>Jane Doe</string-name>\
             </contrib></contrib-group><pub-date iso-8601-date=\"2024-01-15\"><day>15</day>\
             <month>01</month><year>2024</year></pub-date><abstract><p>x</p></abstract>\
             <kwd-group><kwd>a</kwd><kwd>b</kwd></kwd-group><custom-meta-group><custom-meta>\
             <meta-name>author_raw</meta-name>\
             <meta-value>&lt;author&gt;Jane Doe&lt;/author&gt;</meta-value></custom-meta>\
             </custom-meta-group></article-meta></front>"
        ),
        "{xml}"
    );
    let metadata = parse(&xml).unwrap().value.metadata;
    for key in ["title", "author", "date", "keywords", "abstract"] {
        assert_eq!(metadata.get_str(key), document.metadata.get_str(key));
    }
}

#[test]
fn footnotes_keep_their_link() {
    let reference = Node::new(node::FOOTNOTE_REF).prop(prop::LABEL, "1");
    let definition = Node::new(node::FOOTNOTE_DEF).prop(prop::LABEL, "1");
    let xml = emitted(&document([
        Node::new(node::PARAGRAPH).child(reference),
        definition,
    ]));
    assert!(xml.contains("<xref ref-type=\"fn\" rid=\"fn-1\"/>"));
    assert!(xml.contains("<fn id=\"fn-1\"/>"));
    let read = parse(&xml).unwrap().value;
    let body = &read.content.children[0].children;
    assert_eq!(
        body[0].children[0].props.get_str(prop::LABEL),
        body[1].props.get_str(prop::LABEL)
    );
}

#[test]
fn what_cannot_be_written_is_warned_about() {
    let result = emit(&document([
        Node::new(node::LIST)
            .prop(prop::ORDERED, true)
            .prop(prop::START, 3i64),
        Node::new(node::PARAGRAPH).prop(prop::STYLE_ALIGN, "center"),
        Node::new(node::PARAGRAPH).child(
            Node::new(node::LINK)
                .prop(prop::URL, "u")
                .prop(prop::TITLE, "t"),
        ),
    ]))
    .unwrap();
    assert_eq!(result.warnings.len(), 2, "{:?}", result.warnings);
    let xml = String::from_utf8(result.value).unwrap();
    assert!(xml.contains("xlink:title=\"t\""));
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let depth = 50_000;
    let body = format!("{}x{}", "<sec>".repeat(depth), "</sec>".repeat(depth));
    let article = format!("<article><body>{body}</body></article>");
    let document = parse(&article).unwrap().value;
    assert!(emitted(&document).contains(&body));
}

#[test]
fn text_and_elements_beside_the_root_are_kept() {
    let input = "<article><front id=\"f\"/><body><p>a</p></body></article>b<article><front id=\"g\"/></article>";
    let result = parse(input).unwrap();
    assert_eq!(result.warnings.len(), 2, "{:?}", result.warnings);
    let xml = emitted(&result.value);
    assert!(
        xml.contains(
            "<front id=\"f\"/><body><p>a</p><p>b</p><article><front id=\"g\"/></article></body>"
        ),
        "{xml}"
    );
}

#[test]
fn a_reference_to_several_footnotes_survives() {
    body_survives("<p>a<xref ref-type=\"fn\" rid=\"f g\"/></p>");
}

#[test]
fn alternatives_of_a_formula_survive() {
    body_survives(
        "<disp-formula><alternatives><mml:math xmlns:mml=\"http://www.w3.org/1998/Math/MathML\"><mml:mi>E</mml:mi></mml:math><tex-math>E</tex-math></alternatives></disp-formula>",
    );
}

#[test]
fn an_embedded_image_is_referred_to_by_name() {
    let mut document = document([]);
    let id = document.embed(Resource::png(Vec::new()).with_name("a.png"));
    let image = Node::new(node::IMAGE).prop(prop::RESOURCE_ID, id.as_str());
    document.content = Node::new(node::DOCUMENT).child(image);
    let result = emit(&document).unwrap();
    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    let xml = String::from_utf8(result.value).unwrap();
    assert!(xml.contains("<graphic xlink:href=\"a.png\"/>"), "{xml}");
}

#[test]
fn other_encodings_can_be_read() {
    let input = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><article><body><p>\xE9</p></body></article>";
    let result = parse_bytes(input).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert!(emitted(&result.value).contains("<p>\u{e9}</p>"));
}
