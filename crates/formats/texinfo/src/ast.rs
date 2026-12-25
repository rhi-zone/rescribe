//! Texinfo AST.
//!
//! The tree mirrors Texinfo's own command classes (manual, "@-Command Syntax"): brace commands,
//! line commands, block commands and symbol insertions. Fields documented as *source* hold
//! Texinfo source verbatim, with its `@@`-escapes undecoded; everything else holds decoded text.
//!
//! Text is as typed: Texinfo's ASCII conventions for dashes and quotation marks (`---`, ` `` `)
//! are not replaced, since whether they apply depends on the commands around them.

pub use rescribe_format_api::{Diagnostic, Severity, Span};

/// Defines a fieldless enum whose variants each stand for one @-command name.
macro_rules! command_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $text:literal,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vmeta])* $variant,)* }

        impl $name {
            /// The command name, without the `@`.
            pub fn name(self) -> &'static str {
                match self { $($name::$variant => $text,)* }
            }

            /// The command with this name (given without the `@`).
            pub fn from_name(name: &str) -> Option<Self> {
                match name { $($text => Some($name::$variant),)* _ => None }
            }
        }
    };
}

/// A parsed Texinfo document.
///
/// Nothing is implied: the `\input texinfo` line and `@bye` are [`Block::Directive`]s, present
/// only if the source has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TexinfoDoc {
    pub blocks: Vec<Block>,
    pub span: Span,
}

impl TexinfoDoc {
    /// The argument of the first top-level `@settitle`.
    pub fn title(&self) -> Option<&[Inline]> {
        self.blocks.iter().find_map(|block| match block {
            Block::TextLine {
                command, inlines, ..
            } if command == "settitle" => Some(inlines.as_slice()),
            _ => None,
        })
    }

    /// A copy with every span set to [`Span::NONE`].
    pub fn strip_spans(&self) -> Self {
        let mut sink = crate::sink::WithoutSpans(crate::builder::Builder::default());
        crate::walk::walk(&self.blocks, &mut sink);
        sink.0.finish(Span::NONE)
    }
}

/// Dismantles the tree with a worklist: the derived drop glue recurses once per nesting level
/// and overflows the stack on deeply nested input.
impl Drop for TexinfoDoc {
    fn drop(&mut self) {
        let mut blocks = std::mem::take(&mut self.blocks);
        let mut inlines: Vec<Inline> = Vec::new();
        loop {
            while let Some(mut inline) = inlines.pop() {
                match &mut inline {
                    Inline::Styled { children, .. }
                    | Inline::Accent { children, .. }
                    | Inline::Group { children, .. }
                    | Inline::TextLine { children, .. } => inlines.append(children),
                    Inline::Note { children, .. } => blocks.append(children),
                    Inline::Unknown {
                        children: Some(children),
                        ..
                    } => inlines.append(children),
                    Inline::Command { args, .. } => {
                        for arg in args {
                            inlines.append(arg);
                        }
                    }
                    _ => {}
                }
            }
            let Some(mut block) = blocks.pop() else { break };
            match &mut block {
                Block::Heading { inlines: i, .. }
                | Block::Paragraph { inlines: i, .. }
                | Block::Preformatted { inlines: i, .. }
                | Block::TextLine { inlines: i, .. } => inlines.append(i),
                Block::Environment {
                    argument, children, ..
                } => {
                    inlines.append(argument);
                    blocks.append(children);
                }
                Block::List { lead, items, .. } => {
                    blocks.append(lead);
                    for item in items {
                        blocks.append(&mut item.children);
                    }
                }
                Block::DefinitionList { lead, items, .. } => {
                    blocks.append(lead);
                    for item in items {
                        blocks.append(&mut item.children);
                        for term in &mut item.terms {
                            blocks.append(&mut term.before);
                            inlines.append(&mut term.inlines);
                        }
                    }
                }
                Block::Table { lead, rows, .. } => {
                    blocks.append(lead);
                    for cell in rows.iter_mut().flat_map(|row| &mut row.cells) {
                        blocks.append(&mut cell.children);
                    }
                }
                Block::MenuEntry { description, .. } => inlines.append(description),
                Block::RawBlock { .. } | Block::Directive { .. } | Block::Conditional { .. } => {}
            }
        }
    }
}

/// Block-level element.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// A sectioning or heading command. `level` is 0 for `@top` and `@part`, 1 for chapters,
    /// up to 4 for subsubsections.
    Heading {
        level: u8,
        kind: HeadingKind,
        inlines: Vec<Inline>,
        span: Span,
    },
    Paragraph {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Text in which spaces and line breaks count, as inside `@example`, `@display` or between
    /// the entries of `@menu`. Line breaks are `\n` in the text.
    Preformatted {
        inlines: Vec<Inline>,
        span: Span,
    },
    /// Any `@command ... @end command` block whose contents are Texinfo blocks.
    Environment {
        command: Environment,
        /// The rest of the `@command` line.
        argument: Vec<Inline>,
        children: Vec<Block>,
        span: Span,
    },
    /// `@itemize` or `@enumerate`.
    List {
        ordered: bool,
        /// Source of the argument: the mark command, or the first number or letter.
        marker: Option<String>,
        /// What precedes the first `@item`.
        lead: Vec<Block>,
        items: Vec<ListItem>,
        span: Span,
    },
    /// `@table`, `@ftable` or `@vtable`.
    DefinitionList {
        command: TableCommand,
        /// Source of the argument: the command applied to each term, e.g. `@code`.
        format: String,
        lead: Vec<Block>,
        items: Vec<DefinitionItem>,
        span: Span,
    },
    /// `@multitable`.
    Table {
        /// Source of the argument: `@columnfractions ...` or a brace-delimited prototype row.
        columns: String,
        lead: Vec<Block>,
        rows: Vec<TableRow>,
        span: Span,
    },
    /// `* name: node. description` or `* node:: description` inside a menu.
    MenuEntry {
        /// Source of the entry name, when it differs from the node name.
        name: Option<String>,
        /// Source of the node name, including any `(manual)` prefix.
        node: String,
        /// What ends the node name, with the spaces after it: `::  `, `.  `, a tab, or nothing
        /// when the line ends there.
        separator: String,
        /// Preformatted text, as for [`Block::Preformatted`].
        description: Vec<Inline>,
        span: Span,
    },
    /// A block whose contents are not Texinfo text: raw output formats, macro definitions,
    /// `@ignore` and `@verbatim`.
    RawBlock {
        command: RawCommand,
        /// Source of the rest of the command line.
        argument: String,
        /// Every line, including the last, keeps its `\n`.
        content: String,
        span: Span,
    },
    /// A line command whose argument is not running text, e.g. `@node`, `@include`, `@c`.
    ///
    /// The name is `\input` for the TeX line that opens a file, and empty for each line after
    /// `@bye`, which Texinfo processors do not read.
    Directive {
        name: String,
        /// Source of the argument.
        argument: String,
        span: Span,
    },
    /// An `@if...` line, or the `@end` line that goes with it.
    ///
    /// Conditionals select lines of source, whatever these contain: one may enclose items of a
    /// list, part of a paragraph, or the start of a block but not its end. So they are marks in
    /// the tree, here or as [`Inline::Conditional`], and do not hold what they enclose.
    Conditional {
        command: Conditional,
        /// Source of the argument of the `@if...` line; `None` for the `@end` line.
        argument: Option<String>,
        span: Span,
    },
    /// A line command whose argument is running text, e.g. `@center`, `@author`, `@cindex`.
    TextLine {
        command: String,
        inlines: Vec<Inline>,
        span: Span,
    },
}

/// Family a heading command belongs to; with the level it determines the command name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeadingKind {
    /// `@chapter`, `@section`, `@subsection`, `@subsubsection`.
    Numbered,
    /// `@unnumbered`, `@unnumberedsec`, ...
    Unnumbered,
    /// `@appendix`, `@appendixsec`, ...
    Appendix,
    /// `@appendixsection`, the long spelling of `@appendixsec`.
    AppendixSection,
    /// `@chapheading`, `@heading`, `@subheading`, `@subsubheading`: not in the table of contents.
    Heading,
    /// `@majorheading`.
    Major,
    /// `@centerchap`.
    Centered,
    /// `@top`.
    Top,
    /// `@part`.
    Part,
}

const HEADINGS: &[(&str, u8, HeadingKind)] = &[
    ("top", 0, HeadingKind::Top),
    ("part", 0, HeadingKind::Part),
    ("chapter", 1, HeadingKind::Numbered),
    ("section", 2, HeadingKind::Numbered),
    ("subsection", 3, HeadingKind::Numbered),
    ("subsubsection", 4, HeadingKind::Numbered),
    ("unnumbered", 1, HeadingKind::Unnumbered),
    ("unnumberedsec", 2, HeadingKind::Unnumbered),
    ("unnumberedsubsec", 3, HeadingKind::Unnumbered),
    ("unnumberedsubsubsec", 4, HeadingKind::Unnumbered),
    ("appendix", 1, HeadingKind::Appendix),
    ("appendixsec", 2, HeadingKind::Appendix),
    ("appendixsubsec", 3, HeadingKind::Appendix),
    ("appendixsubsubsec", 4, HeadingKind::Appendix),
    ("appendixsection", 2, HeadingKind::AppendixSection),
    ("chapheading", 1, HeadingKind::Heading),
    ("heading", 2, HeadingKind::Heading),
    ("subheading", 3, HeadingKind::Heading),
    ("subsubheading", 4, HeadingKind::Heading),
    ("majorheading", 1, HeadingKind::Major),
    ("centerchap", 1, HeadingKind::Centered),
];

impl HeadingKind {
    /// The command name for this kind at `level`, using the nearest level the kind has.
    pub fn command(self, level: u8) -> &'static str {
        HEADINGS
            .iter()
            .filter(|(_, _, kind)| *kind == self)
            .min_by_key(|(_, l, _)| l.abs_diff(level))
            .map_or("chapter", |(name, _, _)| name)
    }

    /// The level and kind of a heading command.
    pub fn from_command(name: &str) -> Option<(u8, Self)> {
        HEADINGS
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, level, kind)| (*level, *kind))
    }

    /// Whether the command starts a document section, rather than only looking like a heading.
    pub fn is_sectioning(self) -> bool {
        !matches!(self, HeadingKind::Heading | HeadingKind::Major)
    }
}

command_enum! {
    /// Block commands that contain Texinfo blocks.
    Environment {
        Quotation = "quotation",
        SmallQuotation = "smallquotation",
        IndentedBlock = "indentedblock",
        SmallIndentedBlock = "smallindentedblock",
        Example = "example",
        SmallExample = "smallexample",
        Lisp = "lisp",
        SmallLisp = "smalllisp",
        Display = "display",
        SmallDisplay = "smalldisplay",
        Format = "format",
        SmallFormat = "smallformat",
        Menu = "menu",
        DetailMenu = "detailmenu",
        DirEntry = "direntry",
        Float = "float",
        Cartouche = "cartouche",
        Group = "group",
        FlushLeft = "flushleft",
        FlushRight = "flushright",
        RaggedRight = "raggedright",
        Copying = "copying",
        TitlePage = "titlepage",
        DocumentDescription = "documentdescription",
        DocumentInfo = "documentinfo",
        Publication = "publication",
        NodeDescriptionBlock = "nodedescriptionblock",
        DefBlock = "defblock",
        DefFn = "deffn",
        DefFun = "defun",
        DefMac = "defmac",
        DefSpec = "defspec",
        DefVr = "defvr",
        DefVar = "defvar",
        DefOpt = "defopt",
        DefTypeFn = "deftypefn",
        DefTypeFun = "deftypefun",
        DefTypeVr = "deftypevr",
        DefTypeVar = "deftypevar",
        DefCv = "defcv",
        DefIvar = "defivar",
        DefTypeCv = "deftypecv",
        DefTypeIvar = "deftypeivar",
        DefOp = "defop",
        DefMethod = "defmethod",
        DefTypeOp = "deftypeop",
        DefTypeMethod = "deftypemethod",
        DefTp = "deftp",
    }
}

impl Environment {
    /// `@example` and its relatives, whose text is [`Block::Preformatted`].
    pub fn is_preformatted(self) -> bool {
        use Environment::*;
        matches!(
            self,
            Example
                | SmallExample
                | Lisp
                | SmallLisp
                | Display
                | SmallDisplay
                | Format
                | SmallFormat
        ) || self.is_menu()
    }

    #[cfg(any(feature = "reader-ast", feature = "writer-streaming"))]
    /// Whether text directly inside is preformatted, given whether it is where the block stands.
    pub(crate) fn preformats_text(self, outside: bool) -> bool {
        self.is_preformatted() || (outside && !self.is_quotation() && self != Environment::Float)
    }

    pub fn is_menu(self) -> bool {
        use Environment::*;
        matches!(self, Menu | DetailMenu | DirEntry)
    }

    /// Definition commands, whose argument uses braces to group words.
    pub fn is_definition(self) -> bool {
        self.name().starts_with("def") && self != Environment::DefBlock
    }

    pub fn is_quotation(self) -> bool {
        use Environment::*;
        matches!(
            self,
            Quotation | SmallQuotation | IndentedBlock | SmallIndentedBlock
        )
    }
}

command_enum! {
    /// Commands whose lines up to `@end` apply only to some outputs or settings.
    Conditional {
        Clear = "ifclear",
        Set = "ifset",
        CommandDefined = "ifcommanddefined",
        CommandNotDefined = "ifcommandnotdefined",
        Docbook = "ifdocbook",
        Html = "ifhtml",
        Info = "ifinfo",
        Latex = "iflatex",
        Plaintext = "ifplaintext",
        Tex = "iftex",
        Xml = "ifxml",
        NotDocbook = "ifnotdocbook",
        NotHtml = "ifnothtml",
        NotInfo = "ifnotinfo",
        NotLatex = "ifnotlatex",
        NotPlaintext = "ifnotplaintext",
        NotTex = "ifnottex",
        NotXml = "ifnotxml",
    }
}

impl Conditional {
    /// Whether the lines are for a single output format, so that others leave them out.
    pub fn is_single_format(self) -> bool {
        use Conditional::*;
        matches!(self, Docbook | Html | Info | Latex | Plaintext | Tex | Xml)
    }
}

command_enum! {
    /// Two-column table commands.
    TableCommand {
        Table = "table",
        FTable = "ftable",
        VTable = "vtable",
    }
}

command_enum! {
    /// Block commands whose contents are not Texinfo blocks.
    RawCommand {
        Verbatim = "verbatim",
        Tex = "tex",
        Html = "html",
        Latex = "latex",
        Docbook = "docbook",
        Xml = "xml",
        DisplayMath = "displaymath",
        Ignore = "ignore",
        Macro = "macro",
        RMacro = "rmacro",
        LineMacro = "linemacro",
    }
}

/// An `@item` of `@itemize` or `@enumerate`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListItem {
    pub children: Vec<Block>,
    pub span: Span,
}

/// An `@item` of a two-column table, with its `@itemx` lines.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionItem {
    pub terms: Vec<DefinitionTerm>,
    pub children: Vec<Block>,
    pub span: Span,
}

/// First-column text of a two-column table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionTerm {
    /// Written with `@itemx` rather than `@item`.
    pub itemx: bool,
    /// What stands between the term before and this one without ending the terms: index entries,
    /// comments, settings and conditionals.
    pub before: Vec<Block>,
    pub inlines: Vec<Inline>,
    pub span: Span,
}

/// A row in a `@multitable`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableRow {
    /// Written with `@headitem` rather than `@item`.
    pub is_header: bool,
    pub cells: Vec<TableCell>,
    pub span: Span,
}

/// A cell in a `@multitable` row. The first cell's span includes the row command.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableCell {
    pub children: Vec<Block>,
    pub span: Span,
}

/// Inline element.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String, Span),
    /// `@command{text}`.
    Styled {
        style: Style,
        children: Vec<Inline>,
        span: Span,
    },
    /// `@command{arg, arg, ...}`: at most [`ArgCommand::max_args`] arguments.
    Command {
        command: ArgCommand,
        args: Vec<Vec<Inline>>,
        span: Span,
    },
    /// `@footnote{...}`, `@caption{...}` or `@shortcaption{...}`, which contain blocks.
    Note {
        command: NoteCommand,
        children: Vec<Block>,
        span: Span,
    },
    /// An accent command, such as `@'e`, `@v c` or `@'{e}`.
    Accent {
        accent: Accent,
        braced: bool,
        children: Vec<Inline>,
        span: Span,
    },
    /// A symbol insertion or other command without content.
    Symbol(SymbolKind, Span),
    /// `@verb{|text|}`.
    Verb {
        delimiter: char,
        content: String,
        span: Span,
    },
    /// A brace command whose argument is source for something else.
    Raw {
        command: RawInlineCommand,
        content: String,
        span: Span,
    },
    /// Braces that group words in the argument of a definition command.
    Group {
        children: Vec<Inline>,
        span: Span,
    },
    /// A command this crate does not know, normally a macro of the document's own, or a known
    /// one used where it does not work. `children` is `None` if no braces follow.
    Unknown {
        name: String,
        children: Option<Vec<Inline>>,
        span: Span,
    },
    /// A directive that does not interrupt the text around it, such as a comment. It extends to
    /// the end of its line, so no [`Inline::SoftBreak`] follows. The name `\u{7f}` is TeX's
    /// comment character.
    Directive {
        name: String,
        argument: String,
        span: Span,
    },
    /// A line of a conditional within a paragraph; see [`Block::Conditional`]. No
    /// [`Inline::SoftBreak`] follows.
    Conditional {
        command: Conditional,
        argument: Option<String>,
        span: Span,
    },
    /// An index entry on its own line within a paragraph. No [`Inline::SoftBreak`] follows.
    TextLine {
        command: String,
        children: Vec<Inline>,
        span: Span,
    },
    /// `@*`.
    LineBreak {
        span: Span,
    },
    /// The end of a source line.
    SoftBreak {
        span: Span,
    },
}

command_enum! {
    /// Brace commands that take one argument of running text.
    Style {
        Strong = "strong",
        Emphasis = "emph",
        Code = "code",
        Var = "var",
        File = "file",
        CommandName = "command",
        Option = "option",
        Env = "env",
        Samp = "samp",
        Kbd = "kbd",
        Key = "key",
        Dfn = "dfn",
        Cite = "cite",
        IndicateUrl = "indicateurl",
        Roman = "r",
        SmallCaps = "sc",
        Italic = "i",
        Bold = "b",
        Typewriter = "t",
        SansSerif = "sansserif",
        Slanted = "slanted",
        AsIs = "asis",
        NoBreak = "w",
        Superscript = "sup",
        Subscript = "sub",
        TitleFont = "titlefont",
        HeadItemFont = "headitemfont",
        Dimension = "dmn",
        ClickSequence = "clicksequence",
        Hyphenation = "hyphenation",
        SeeAlso = "seealso",
        SeeEntry = "seeentry",
        SortAs = "sortas",
        ErrorMessage = "errormsg",
    }
}

impl Style {
    /// Whether the text is code, in which dashes and quotation marks stand for themselves.
    pub fn is_code(self) -> bool {
        use Style::*;
        matches!(
            self,
            Code | CommandName | Env | File | IndicateUrl | Kbd | Key | Option | Samp | Typewriter
        )
    }
}

command_enum! {
    /// Brace commands that contain blocks, apart from the text they stand in.
    NoteCommand {
        Footnote = "footnote",
        Caption = "caption",
        ShortCaption = "shortcaption",
    }
}

command_enum! {
    /// Accent commands. They apply to a letter in braces, or to the next character.
    Accent {
        Umlaut = "\"",
        Acute = "'",
        Cedilla = ",",
        Macron = "=",
        Circumflex = "^",
        Grave = "`",
        Tilde = "~",
        Dot = "dotaccent",
        /// `@dotless{i}` and `@dotless{j}`: the letter without its dot.
        Dotless = "dotless",
        DoubleAcute = "H",
        Ogonek = "ogonek",
        Ring = "ringaccent",
        Tie = "tieaccent",
        Breve = "u",
        Underbar = "ubaraccent",
        Underdot = "udotaccent",
        Caron = "v",
    }
}

impl Accent {
    #[cfg(any(feature = "reader-ast", feature = "writer-streaming"))]
    /// Whether the command is a word, which a space separates from a letter without braces.
    pub(crate) fn is_word(self) -> bool {
        self.name().starts_with(|c: char| c.is_ascii_alphabetic())
    }

    /// The Unicode combining character for the accent; `None` for [`Dotless`](Accent::Dotless).
    pub fn combining(self) -> Option<char> {
        Some(match self {
            Accent::Umlaut => '\u{308}',
            Accent::Acute => '\u{301}',
            Accent::Cedilla => '\u{327}',
            Accent::Macron => '\u{304}',
            Accent::Circumflex => '\u{302}',
            Accent::Grave => '\u{300}',
            Accent::Tilde => '\u{303}',
            Accent::Dot => '\u{307}',
            Accent::Dotless => return None,
            Accent::DoubleAcute => '\u{30b}',
            Accent::Ogonek => '\u{328}',
            Accent::Ring => '\u{30a}',
            Accent::Tie => '\u{361}',
            Accent::Breve => '\u{306}',
            Accent::Underbar => '\u{331}',
            Accent::Underdot => '\u{323}',
            Accent::Caron => '\u{30c}',
        })
    }
}

command_enum! {
    /// Brace commands that take comma-separated arguments.
    ArgCommand {
        Uref = "uref",
        Url = "url",
        Email = "email",
        Xref = "xref",
        Ref = "ref",
        Pxref = "pxref",
        InfoRef = "inforef",
        Link = "link",
        Image = "image",
        Abbr = "abbr",
        Acronym = "acronym",
        Anchor = "anchor",
        NamedAnchor = "namedanchor",
        Value = "value",
        Unicode = "U",
        InlineFmt = "inlinefmt",
        InlineFmtIfElse = "inlinefmtifelse",
        InlineIfClear = "inlineifclear",
        InlineIfSet = "inlineifset",
    }
}

impl ArgCommand {
    /// How many arguments the command takes; commas in the last one are text.
    pub fn max_args(self) -> usize {
        use ArgCommand::*;
        match self {
            Xref | Ref | Pxref | Image => 5,
            Uref | Url | InfoRef | Link | InlineFmtIfElse => 3,
            Email | Abbr | Acronym | NamedAnchor | InlineFmt | InlineIfClear | InlineIfSet => 2,
            Anchor | Value | Unicode => 1,
        }
    }
}

command_enum! {
    /// Brace commands whose content is kept as source.
    RawInlineCommand {
        /// Content mixes Texinfo and TeX syntax, and its braces nest.
        Math = "math",
        /// Content is `format, raw text`.
        InlineRaw = "inlineraw",
    }
}

command_enum! {
    /// Commands without content. Those with [`takes_braces`](SymbolKind::takes_braces) are
    /// written `@name{}`.
    SymbolKind {
        /// `@ ` (an at sign and a space).
        Space = " ",
        Tab = "\t",
        /// An at sign that ends its line; the line break is part of the command.
        Newline = "\n",
        Hyphen = "-",
        /// `@/`: a line break is allowed here.
        BreakAllowed = "/",
        /// `@:`: the punctuation before it does not end a sentence.
        NotSentenceEnd = ":",
        EndPeriod = ".",
        EndQuestion = "?",
        EndExclamation = "!",
        /// `@|`: separates the parts of a page heading.
        HeadingSeparator = "|",
        Ampersand = "&",
        MathBackslash = "\\",
        SubEntry = "subentry",
        Refill = "refill",
        ThisChapter = "thischapter",
        ThisChapterName = "thischaptername",
        ThisChapterNum = "thischapternum",
        ThisSection = "thissection",
        ThisSectionName = "thissectionname",
        ThisSectionNum = "thissectionnum",
        ThisPart = "thispart",
        ThisFile = "thisfile",
        ThisPage = "thispage",
        ThisTitle = "thistitle",
        AtChar = "atchar",
        LeftBraceChar = "lbracechar",
        RightBraceChar = "rbracechar",
        BackslashChar = "backslashchar",
        HashChar = "hashchar",
        AmpChar = "ampchar",
        Comma = "comma",
        Dots = "dots",
        EndDots = "enddots",
        Minus = "minus",
        Bullet = "bullet",
        Copyright = "copyright",
        Registered = "registeredsymbol",
        LaTeX = "LaTeX",
        TeX = "TeX",
        Tie = "tie",
        Euro = "euro",
        Pounds = "pounds",
        Degree = "textdegree",
        Geq = "geq",
        Leq = "leq",
        Arrow = "arrow",
        Click = "click",
        Equiv = "equiv",
        Error = "error",
        Expansion = "expansion",
        Point = "point",
        Print = "print",
        Result = "result",
        QuoteDblLeft = "quotedblleft",
        QuoteDblRight = "quotedblright",
        QuoteLeft = "quoteleft",
        QuoteRight = "quoteright",
        QuoteDblBase = "quotedblbase",
        QuoteSinglBase = "quotesinglbase",
        GuillemetLeft = "guillemetleft",
        GuillemetRight = "guillemetright",
        GuillemotLeft = "guillemotleft",
        GuillemotRight = "guillemotright",
        GuilsinglLeft = "guilsinglleft",
        GuilsinglRight = "guilsinglright",
        ExclamDown = "exclamdown",
        QuestionDown = "questiondown",
        AUpperRing = "AA",
        ALowerRing = "aa",
        AeUpper = "AE",
        AeLower = "ae",
        EthUpper = "DH",
        EthLower = "dh",
        LUpperStroke = "L",
        LLowerStroke = "l",
        OUpperStroke = "O",
        OLowerStroke = "o",
        OeUpper = "OE",
        OeLower = "oe",
        OrdFeminine = "ordf",
        OrdMasculine = "ordm",
        SharpS = "ss",
        ThornUpper = "TH",
        ThornLower = "th",
        Today = "today",
    }
}

impl SymbolKind {
    pub fn takes_braces(self) -> bool {
        use SymbolKind::*;
        self.name().starts_with(|c: char| c.is_ascii_alphabetic())
            && !matches!(
                self,
                SubEntry
                    | Refill
                    | ThisChapter
                    | ThisChapterName
                    | ThisChapterNum
                    | ThisSection
                    | ThisSectionName
                    | ThisSectionNum
                    | ThisPart
                    | ThisFile
                    | ThisPage
                    | ThisTitle
            )
    }

    /// The text the symbol stands for; empty for commands that only affect formatting or whose
    /// value depends on the output.
    pub fn text(self) -> &'static str {
        use SymbolKind::*;
        match self {
            Space | Tab | Newline => " ",
            EndPeriod => ".",
            EndQuestion => "?",
            EndExclamation => "!",
            Ampersand | AmpChar => "&",
            MathBackslash | BackslashChar => "\\",
            AtChar => "@",
            LeftBraceChar => "{",
            RightBraceChar => "}",
            HashChar => "#",
            Comma => ",",
            Dots | EndDots => "\u{2026}",
            Minus => "\u{2212}",
            Bullet => "\u{2022}",
            Copyright => "\u{a9}",
            Registered => "\u{ae}",
            LaTeX => "LaTeX",
            TeX => "TeX",
            Tie => "\u{a0}",
            Euro => "\u{20ac}",
            Pounds => "\u{a3}",
            Degree => "\u{b0}",
            Geq => "\u{2265}",
            Leq => "\u{2264}",
            Arrow | Click => "\u{2192}",
            Equiv => "\u{2261}",
            Error => "error\u{2192}",
            Expansion => "\u{21a6}",
            Point => "\u{2605}",
            Print => "\u{22a3}",
            Result => "\u{21d2}",
            QuoteDblLeft => "\u{201c}",
            QuoteDblRight => "\u{201d}",
            QuoteLeft => "\u{2018}",
            QuoteRight => "\u{2019}",
            QuoteDblBase => "\u{201e}",
            QuoteSinglBase => "\u{201a}",
            GuillemetLeft | GuillemotLeft => "\u{ab}",
            GuillemetRight | GuillemotRight => "\u{bb}",
            GuilsinglLeft => "\u{2039}",
            GuilsinglRight => "\u{203a}",
            ExclamDown => "\u{a1}",
            QuestionDown => "\u{bf}",
            AUpperRing => "\u{c5}",
            ALowerRing => "\u{e5}",
            AeUpper => "\u{c6}",
            AeLower => "\u{e6}",
            EthUpper => "\u{d0}",
            EthLower => "\u{f0}",
            LUpperStroke => "\u{141}",
            LLowerStroke => "\u{142}",
            OUpperStroke => "\u{d8}",
            OLowerStroke => "\u{f8}",
            OeUpper => "\u{152}",
            OeLower => "\u{153}",
            OrdFeminine => "\u{aa}",
            OrdMasculine => "\u{ba}",
            SharpS => "\u{df}",
            ThornUpper => "\u{de}",
            ThornLower => "\u{fe}",
            Hyphen | BreakAllowed | NotSentenceEnd | HeadingSeparator | SubEntry | Refill
            | ThisChapter | ThisChapterName | ThisChapterNum | ThisSection | ThisSectionName
            | ThisSectionNum | ThisPart | ThisFile | ThisPage | ThisTitle | Today => "",
        }
    }
}
