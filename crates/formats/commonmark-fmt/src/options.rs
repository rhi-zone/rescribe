//! Types shared by the AST and the event stream: source details a round trip
//! needs, and link definitions.

use rescribe_format_api::{Diagnostic, Severity, Span};

macro_rules! syntax_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
        pub enum $name { $($(#[$vmeta])* $variant),+ }
    };
}

#[cfg(feature = "frontmatter")]
syntax_enum!(
    /// Front-matter delimiter: `---` for YAML, `+++` for TOML.
    FrontMatterKind { Yaml, Toml }
);

#[cfg(feature = "tables")]
syntax_enum!(
    /// Per-column alignment of a GFM table.
    ColumnAlignment {
        None,
        Left,
        Center,
        Right,
    }
);

syntax_enum!(
    /// How a heading is written. Only setext headings can span lines, and only
    /// levels 1 and 2 have a setext form.
    HeadingStyle { Atx, Setext }
);

syntax_enum!(
    /// How a code block is delimited. Indented blocks have no info string.
    CodeBlockStyle {
        Backticks,
        Tildes,
        Indented,
    }
);

syntax_enum!(
    /// The character a thematic break is drawn with.
    ThematicBreakMarker {
        Hyphen,
        Asterisk,
        Underscore,
    }
);

syntax_enum!(
    /// The delimiter character of emphasis and strong emphasis.
    EmphasisMarker {
        Asterisk,
        Underscore,
    }
);

#[cfg(feature = "strikethrough")]
syntax_enum!(
    /// Whether strikethrough is delimited by `~` or `~~`.
    StrikethroughMarker { Single, Double }
);

syntax_enum!(
    /// How a hard line break is written: two trailing spaces or a backslash.
    HardBreakStyle { Spaces, Backslash }
);

syntax_enum!(
    /// The punctuation after an ordered-list number: `1.` or `1)`.
    OrderedMarker { Period, Paren }
);

/// Distinguishes ordered from unordered lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum ListKind {
    Unordered {
        /// `-`, `*`, or `+`; anything else is emitted as `-`.
        marker: char,
    },
    Ordered {
        /// The number of the first item.
        start: u64,
        marker: OrderedMarker,
    },
}

/// How a link or image names its destination.
///
/// Labels are source text with whitespace collapsed; backslash escapes are
/// kept, because CommonMark matches labels before resolving escapes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub enum LinkKind<L = String> {
    /// `[text](url "title")`
    Inline,
    /// `[text][label]`. The label must match a link definition; so must the
    /// labels of `Collapsed` and `Shortcut`.
    Full { label: L },
    /// `[label][]`
    Collapsed { label: L },
    /// `[label]`
    Shortcut { label: L },
    /// `<url>` or `<user@example.com>`. Links only.
    Autolink,
}

impl<L> LinkKind<L> {
    /// Convert the label, if there is one.
    pub fn map<M>(self, f: impl FnOnce(L) -> M) -> LinkKind<M> {
        match self {
            LinkKind::Inline => LinkKind::Inline,
            LinkKind::Full { label } => LinkKind::Full { label: f(label) },
            LinkKind::Collapsed { label } => LinkKind::Collapsed { label: f(label) },
            LinkKind::Shortcut { label } => LinkKind::Shortcut { label: f(label) },
            LinkKind::Autolink => LinkKind::Autolink,
        }
    }

    pub fn as_ref(&self) -> LinkKind<&L> {
        match self {
            LinkKind::Inline => LinkKind::Inline,
            LinkKind::Full { label } => LinkKind::Full { label },
            LinkKind::Collapsed { label } => LinkKind::Collapsed { label },
            LinkKind::Shortcut { label } => LinkKind::Shortcut { label },
            LinkKind::Autolink => LinkKind::Autolink,
        }
    }
}

/// The number of an ordered list's item, as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct ItemNumber {
    pub value: u64,
    /// How many digits it has, leading zeros included.
    pub digits: u8,
}

/// The extensions to CommonMark that a reader is to recognize.
///
/// Those whose Cargo feature is off can't be. Cargo turns a feature on for a
/// whole build if any crate in it asks for it, so a reader of a certain dialect
/// has to choose here. Start from a constant, as fields may be added:
///
/// ```
/// use commonmark_fmt::Extensions;
///
/// let gfm = Extensions {
///     tables: true,
///     task_lists: true,
///     strikethrough: true,
///     ..Extensions::NONE
/// };
/// # let _ = gfm;
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct Extensions {
    pub tables: bool,
    pub task_lists: bool,
    pub strikethrough: bool,
    pub front_matter: bool,
    pub footnotes: bool,
    pub definition_lists: bool,
    pub math: bool,
}

impl Extensions {
    /// Plain CommonMark.
    pub const NONE: Extensions = Extensions {
        tables: false,
        task_lists: false,
        strikethrough: false,
        front_matter: false,
        footnotes: false,
        definition_lists: false,
        math: false,
    };

    /// All that are compiled in, which functions without a choice use.
    pub const COMPILED: Extensions = Extensions {
        tables: cfg!(feature = "tables"),
        task_lists: cfg!(feature = "task-lists"),
        strikethrough: cfg!(feature = "strikethrough"),
        front_matter: cfg!(feature = "frontmatter"),
        footnotes: cfg!(feature = "footnotes"),
        definition_lists: cfg!(feature = "definition-lists"),
        math: cfg!(feature = "math"),
    };

    /// A diagnostic for each extension that is asked for but not compiled in, so
    /// that its syntax is read as text. `parse_with` reports them itself; the
    /// event APIs have no diagnostics.
    pub fn missing(self) -> Vec<Diagnostic> {
        let compiled = Self::COMPILED;
        [
            (self.tables, compiled.tables, "tables"),
            (self.task_lists, compiled.task_lists, "task-lists"),
            (self.strikethrough, compiled.strikethrough, "strikethrough"),
            (self.front_matter, compiled.front_matter, "frontmatter"),
            (self.footnotes, compiled.footnotes, "footnotes"),
            (
                self.definition_lists,
                compiled.definition_lists,
                "definition-lists",
            ),
            (self.math, compiled.math, "math"),
        ]
        .into_iter()
        .filter(|&(asked, compiled, _)| asked && !compiled)
        .map(|(_, _, feature)| Diagnostic {
            span: Span::NONE,
            severity: Severity::Warning,
            message: format!("not recognized: commonmark-fmt was built without `{feature}`"),
            code: "commonmark::missing-extension",
        })
        .collect()
    }
}

/// A link reference definition (`[label]: url "title"`).
///
/// If several have the same label, the first one counts.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
pub struct LinkDef {
    /// In the same form as [`LinkKind`]'s labels.
    pub label: String,
    pub url: String,
    pub title: Option<String>,
    pub span: Span,
}
