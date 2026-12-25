//! The FB2 document tree.
//!
//! FB2 is an XML vocabulary, and real files break its schema all the time: a `<cite>` inside a
//! `<cite>`, metadata out of order, a paragraph inside a paragraph. The tree therefore keeps every
//! element where it was found, typed by [`Tag`], and [`Tag::allows`] says what the schema permits.
//! Metadata has typed views on top: [`FictionBook::authors`](crate::FictionBook::authors) and its
//! neighbors, [`Binary`].

use std::borrow::Cow;

use base64::Engine;

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// The FictionBook 2.x namespace, the default namespace of written documents.
pub const FB2_NAMESPACE: &str = "http://www.gribuser.ru/xml/fictionbook/2.0";
/// The XLink namespace, bound to `l` in written documents.
pub const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";

macro_rules! tags {
    ($($variant:ident = $name:literal,)*) => {
        /// An element name.
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum Tag {
            $(#[doc = concat!("`<", $name, ">`")] $variant,)*
            /// An element the FB2 schema doesn't define, with its name as written. For any other,
            /// [`Tag::from_name`] gives the variant that readers use.
            Other(String),
        }

        impl Tag {
            pub fn from_name(name: &str) -> Tag {
                match name {
                    $($name => Tag::$variant,)*
                    _ => Tag::Other(name.to_string()),
                }
            }

            pub fn name(&self) -> &str {
                match self {
                    $(Tag::$variant => $name,)*
                    Tag::Other(name) => name,
                }
            }
        }
    };
}

tags! {
    FictionBook = "FictionBook",
    Stylesheet = "stylesheet",
    Description = "description",
    TitleInfo = "title-info",
    SrcTitleInfo = "src-title-info",
    DocumentInfo = "document-info",
    PublishInfo = "publish-info",
    CustomInfo = "custom-info",
    Output = "output",
    OutputDocumentClass = "output-document-class",
    Part = "part",
    Genre = "genre",
    Author = "author",
    BookTitle = "book-title",
    Annotation = "annotation",
    Keywords = "keywords",
    Date = "date",
    Coverpage = "coverpage",
    Lang = "lang",
    SrcLang = "src-lang",
    Translator = "translator",
    Sequence = "sequence",
    ProgramUsed = "program-used",
    SrcUrl = "src-url",
    SrcOcr = "src-ocr",
    Id = "id",
    Version = "version",
    History = "history",
    Publisher = "publisher",
    BookName = "book-name",
    City = "city",
    Year = "year",
    Isbn = "isbn",
    FirstName = "first-name",
    MiddleName = "middle-name",
    LastName = "last-name",
    Nickname = "nickname",
    HomePage = "home-page",
    Email = "email",
    Body = "body",
    Section = "section",
    Title = "title",
    Epigraph = "epigraph",
    Image = "image",
    P = "p",
    Poem = "poem",
    Stanza = "stanza",
    V = "v",
    Cite = "cite",
    Subtitle = "subtitle",
    TextAuthor = "text-author",
    EmptyLine = "empty-line",
    Table = "table",
    Tr = "tr",
    Th = "th",
    Td = "td",
    Strong = "strong",
    Emphasis = "emphasis",
    Style = "style",
    A = "a",
    Strikethrough = "strikethrough",
    Sub = "sub",
    Sup = "sup",
    Code = "code",
    Binary = "binary",
}

impl Tag {
    /// Whether the FictionBook 2.x schema permits `child` somewhere directly inside `self`.
    ///
    /// Always true inside [`Tag::Other`], and inside `<empty-line>`, which the schema leaves
    /// untyped.
    pub fn allows(&self, child: &Tag) -> bool {
        use Tag::*;
        match self {
            FictionBook => matches!(child, Stylesheet | Description | Body | Binary),
            Description => matches!(
                child,
                TitleInfo | SrcTitleInfo | DocumentInfo | PublishInfo | CustomInfo | Output
            ),
            TitleInfo | SrcTitleInfo => matches!(
                child,
                Genre
                    | Author
                    | BookTitle
                    | Annotation
                    | Keywords
                    | Date
                    | Coverpage
                    | Lang
                    | SrcLang
                    | Translator
                    | Sequence
            ),
            DocumentInfo => matches!(
                child,
                Author | ProgramUsed | Date | SrcUrl | SrcOcr | Id | Version | History | Publisher
            ),
            PublishInfo => {
                matches!(child, BookName | Publisher | City | Year | Isbn | Sequence)
            }
            Author | Translator | Publisher => matches!(
                child,
                FirstName | MiddleName | LastName | Nickname | HomePage | Email | Id
            ),
            Sequence => matches!(child, Sequence),
            Output => matches!(child, Part | OutputDocumentClass),
            OutputDocumentClass => matches!(child, Part),
            Coverpage => matches!(child, Image),
            Body => matches!(child, Image | Title | Epigraph | Section),
            Section => matches!(
                child,
                Title
                    | Epigraph
                    | Image
                    | Annotation
                    | Section
                    | P
                    | Poem
                    | Subtitle
                    | Cite
                    | EmptyLine
                    | Table
            ),
            Title => matches!(child, P | EmptyLine),
            Epigraph => matches!(child, P | Poem | Cite | EmptyLine | TextAuthor),
            Annotation | History => {
                matches!(child, P | Poem | Cite | Subtitle | Table | EmptyLine)
            }
            Cite => matches!(child, P | Poem | EmptyLine | Subtitle | Table | TextAuthor),
            Poem => matches!(
                child,
                Title | Epigraph | Subtitle | Stanza | TextAuthor | Date
            ),
            Stanza => matches!(child, Title | Subtitle | V),
            Table => matches!(child, Tr),
            Tr => matches!(child, Th | Td),
            P | Subtitle | V | TextAuthor | Th | Td | Strong | Emphasis | Style | Strikethrough
            | Sub | Sup | Code => child.is_inline(),
            A => child.is_inline() && *child != A,
            EmptyLine | Other(_) => true,
            _ => false,
        }
    }

    /// The children of an element that the schema gives as a sequence.
    fn child_order(&self) -> &'static [Tag] {
        use Tag::*;
        match self {
            FictionBook => &[Stylesheet, Description, Body, Binary],
            Description => &[
                TitleInfo,
                SrcTitleInfo,
                DocumentInfo,
                PublishInfo,
                CustomInfo,
                Output,
            ],
            TitleInfo | SrcTitleInfo => &[
                Genre, Author, BookTitle, Annotation, Keywords, Date, Coverpage, Lang, SrcLang,
                Translator, Sequence,
            ],
            DocumentInfo => &[
                Author,
                ProgramUsed,
                Date,
                SrcUrl,
                SrcOcr,
                Id,
                Version,
                History,
                Publisher,
            ],
            PublishInfo => &[BookName, Publisher, City, Year, Isbn, Sequence],
            Author | Translator | Publisher => &[
                FirstName, MiddleName, LastName, Nickname, HomePage, Email, Id,
            ],
            _ => &[],
        }
    }

    fn is_inline(&self) -> bool {
        use Tag::*;
        matches!(
            self,
            Strong | Emphasis | Style | A | Strikethrough | Sub | Sup | Code | Image
        )
    }

    /// Whether whitespace directly inside this element is content. In the others the schema allows
    /// only elements, so whitespace there is formatting.
    ///
    /// `parent` decides `<publisher>`: a person in `<document-info>`, a string in
    /// `<publish-info>`.
    pub fn has_text(&self, parent: Option<&Tag>) -> bool {
        use Tag::*;
        match self {
            Publisher => parent != Some(&DocumentInfo),
            FictionBook | Description | TitleInfo | SrcTitleInfo | DocumentInfo | PublishInfo
            | Author | Translator | Sequence | Output | OutputDocumentClass | Part | Coverpage
            | Body | Section | Title | Epigraph | Annotation | History | Cite | Poem | Stanza
            | Table | Tr | Image | EmptyLine => false,
            _ => true,
        }
    }
}

/// An attribute, with its name as written, prefix included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute<'a> {
    pub name: Cow<'a, str>,
    /// Unescaped.
    pub value: Cow<'a, str>,
}

impl<'a> Attribute<'a> {
    pub fn new(name: impl Into<Cow<'a, str>>, value: impl Into<Cow<'a, str>>) -> Self {
        Attribute {
            name: name.into(),
            value: value.into(),
        }
    }

    /// The name without its namespace prefix.
    pub fn local_name(&self) -> &str {
        local_name(&self.name)
    }

    pub fn into_owned(self) -> Attribute<'static> {
        Attribute {
            name: Cow::Owned(self.name.into_owned()),
            value: Cow::Owned(self.value.into_owned()),
        }
    }

    pub(crate) fn borrowed(&self) -> Attribute<'_> {
        Attribute {
            name: Cow::Borrowed(&self.name),
            value: Cow::Borrowed(&self.value),
        }
    }
}

pub(crate) fn local_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

/// An element and everything inside it, in document order.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub tag: Tag,
    pub attributes: Vec<Attribute<'static>>,
    pub children: Vec<Node>,
    /// From the `<` of the start tag to the end of the end tag.
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Element(Element),
    /// Unescaped character data. The parser never produces an empty text node, two in a row, or a
    /// whitespace-only one where [`Tag::has_text`] is false: a tree with those is written, but reads
    /// back without them.
    Text {
        text: String,
        span: Span,
    },
    Comment {
        text: String,
        span: Span,
    },
    /// What stands between `<?` and `?>`.
    ProcessingInstruction {
        text: String,
        span: Span,
    },
    /// What stands between `<!DOCTYPE` and its `>`.
    Doctype {
        text: String,
        span: Span,
    },
}

impl Node {
    pub fn text(text: impl Into<String>) -> Node {
        Node::Text {
            text: text.into(),
            span: Span::NONE,
        }
    }

    pub fn as_element(&self) -> Option<&Element> {
        match self {
            Node::Element(element) => Some(element),
            _ => None,
        }
    }
}

impl From<Element> for Node {
    fn from(element: Element) -> Node {
        Node::Element(element)
    }
}

impl Element {
    pub fn new(tag: Tag) -> Self {
        Element {
            tag,
            attributes: Vec::new(),
            children: Vec::new(),
            span: Span::NONE,
        }
    }

    pub fn with_attribute(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes
            .push(Attribute::new(name.into(), value.into()));
        self
    }

    pub fn with_child(mut self, child: impl Into<Node>) -> Self {
        self.children.push(child.into());
        self
    }

    pub fn with_children(mut self, children: impl IntoIterator<Item = Node>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn with_text(self, text: impl Into<String>) -> Self {
        self.with_child(Node::text(text))
    }

    /// The value of the first attribute with this name, ignoring namespace prefixes: `attr("href")`
    /// finds `l:href` and `xlink:href`. The XLink type of a link is only reachable through
    /// [`Element::attributes`], since `attr("type")` prefers the unprefixed `type`.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a.name == name)
            .or_else(|| self.attributes.iter().find(|a| a.local_name() == name))
            .map(|a| &*a.value)
    }

    /// Insert `child` where the schema wants it among the children, after others of its kind.
    ///
    /// Orders the children of elements whose content the schema gives as a sequence. Elsewhere, and
    /// for a child the schema doesn't allow, this appends.
    pub fn insert(&mut self, child: Element) {
        let order = self.tag.child_order();
        let rank = |tag: &Tag| order.iter().position(|t| t == tag);
        let at = rank(&child.tag).and_then(|new| {
            self.children.iter().position(|n| {
                n.as_element()
                    .and_then(|e| rank(&e.tag))
                    .is_some_and(|old| old > new)
            })
        });
        self.children
            .insert(at.unwrap_or(self.children.len()), child.into());
    }

    /// An `<a>` to `href`: a URL, or `#` and an id.
    pub fn link(href: &str) -> Self {
        Element::new(Tag::A).with_attribute("l:href", href)
    }

    /// An `<image>` showing the binary with this id.
    pub fn image(id: &str) -> Self {
        Element::new(Tag::Image).with_attribute("l:href", format!("#{id}"))
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(Node::as_element)
    }

    pub fn children_with<'a>(&'a self, tag: &'a Tag) -> impl Iterator<Item = &'a Element> {
        self.elements().filter(move |e| e.tag == *tag)
    }

    pub fn child(&self, tag: &Tag) -> Option<&Element> {
        self.elements().find(|e| e.tag == *tag)
    }

    /// All text inside this element.
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut open = vec![self.children.iter()];
        while let Some(nodes) = open.last_mut() {
            match nodes.next() {
                Some(Node::Text { text, .. }) => out.push_str(text),
                Some(Node::Element(element)) => open.push(element.children.iter()),
                Some(_) => {}
                None => {
                    open.pop();
                }
            }
        }
        out
    }

    /// The trimmed text of the first child with this tag.
    pub fn child_text(&self, tag: &Tag) -> Option<String> {
        self.child(tag).map(|e| e.text().trim().to_string())
    }
}

/// Unlinks descendants iteratively: the derived drop would recurse once per nesting level and
/// overflow the stack on deeply nested input.
impl Drop for Element {
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
        while let Some(node) = pending.pop() {
            if let Node::Element(mut element) = node {
                pending.append(&mut element.children);
            }
        }
    }
}

/// A parsed FB2 document.
#[derive(Debug, Clone, PartialEq)]
pub struct FictionBook {
    /// Nodes before the root element. The XML declaration is not among them: documents are always
    /// written as UTF-8.
    pub prolog: Vec<Node>,
    /// The `<FictionBook>` element. Its attributes leave out the declarations of
    /// [`FB2_NAMESPACE`] as default namespace and [`XLINK_NAMESPACE`] as `l`, which are written
    /// for every document that doesn't bind those names differently.
    pub root: Element,
    /// Nodes after the root element.
    pub epilog: Vec<Node>,
}

impl Default for FictionBook {
    fn default() -> Self {
        FictionBook {
            prolog: Vec::new(),
            root: Element::new(Tag::FictionBook),
            epilog: Vec::new(),
        }
    }
}

impl FictionBook {
    pub fn description(&self) -> Option<&Element> {
        self.root.child(&Tag::Description)
    }

    pub fn title_info(&self) -> Option<&Element> {
        self.description()?.child(&Tag::TitleInfo)
    }

    pub fn book_title(&self) -> Option<String> {
        self.title_info()?.child_text(&Tag::BookTitle)
    }

    pub fn bodies(&self) -> impl Iterator<Item = &Element> {
        self.root.children_with(&Tag::Body)
    }

    pub fn binaries(&self) -> impl Iterator<Item = Binary<'_>> {
        self.root
            .children_with(&Tag::Binary)
            .map(|element| Binary { element })
    }

    /// Set every span to [`Span::NONE`], to compare trees from different inputs.
    pub fn strip_spans(&mut self) {
        self.root.span = Span::NONE;
        let mut pending = vec![&mut self.prolog, &mut self.root.children, &mut self.epilog];
        while let Some(nodes) = pending.pop() {
            for node in nodes {
                match node {
                    Node::Element(element) => {
                        element.span = Span::NONE;
                        pending.push(&mut element.children);
                    }
                    Node::Text { span, .. }
                    | Node::Comment { span, .. }
                    | Node::ProcessingInstruction { span, .. }
                    | Node::Doctype { span, .. } => *span = Span::NONE,
                }
            }
        }
    }
}

/// An embedded file.
#[derive(Debug, Clone, Copy)]
pub struct Binary<'a> {
    pub element: &'a Element,
}

impl<'a> Binary<'a> {
    pub fn id(&self) -> Option<&'a str> {
        self.element.attr("id")
    }

    pub fn content_type(&self) -> Option<&'a str> {
        self.element.attr("content-type")
    }

    pub fn data(&self) -> Result<Vec<u8>, base64::DecodeError> {
        let mut text = self.element.text();
        text.retain(|c| !c.is_ascii_whitespace());
        base64::engine::general_purpose::STANDARD.decode(text)
    }
}

impl Element {
    /// A `<binary>` holding `data`.
    pub fn binary(id: &str, content_type: &str, data: &[u8]) -> Self {
        Element::new(Tag::Binary)
            .with_attribute("id", id)
            .with_attribute("content-type", content_type)
            .with_text(base64::engine::general_purpose::STANDARD.encode(data))
    }
}
