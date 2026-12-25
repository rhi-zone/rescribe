//! AST <-> `rescribe::Document` translation.
//!
//! XWiki parameters are kept, in source form, in the `xwiki:params` property of
//! the node they apply to. The ones with a meaning in other formats are in the
//! general properties as well; the writer goes by those where they differ.

#[cfg(feature = "reader-ast")]
mod read;
#[cfg(feature = "writer-builder")]
mod write;

#[cfg(feature = "reader-ast")]
pub use read::{parse, parse_with_options};
#[cfg(feature = "writer-builder")]
pub use write::{emit, emit_with_options};

const PARAMS: &str = "xwiki:params";
const MACRO_NAME: &str = "xwiki:macro-name";
const MACRO_PARAMS: &str = "xwiki:macro-params";
/// The source ended before the closing tag.
const UNCLOSED: &str = "xwiki:unclosed";
/// `{{{ }}}` rather than `{{code}}` or `##`.
const VERBATIM: &str = "xwiki:verbatim";
const MONOSPACE: &str = "xwiki:monospace";
/// A blockquote written with `>` rather than `{{quote}}`.
const QUOTE_LINES: &str = "xwiki:quote-lines";
const EMPTY_LINES: &str = "xwiki:empty-lines";
/// Link or image without brackets.
const FREESTANDING: &str = "xwiki:freestanding";
/// Link whose text is its URL.
const UNLABELED: &str = "xwiki:unlabeled";
/// Cell written with `!!` / `!=`.
const BANG: &str = "xwiki:bang";

/// Where math nodes keep their LaTeX source, by the convention of
/// `rescribe-math`.
const MATH_SOURCE: &str = "math:source";

/// CSS properties in the `style` parameter that the IR has properties for.
const CSS: [(&str, &str); 5] = [
    (rescribe_std::prop::STYLE_COLOR, "color"),
    (rescribe_std::prop::STYLE_BG_COLOR, "background-color"),
    (rescribe_std::prop::STYLE_FONT, "font-family"),
    (rescribe_std::prop::STYLE_SIZE, "font-size"),
    (rescribe_std::prop::STYLE_ALIGN, "text-align"),
];

/// Nodes nested deeper than this are kept as source text: `Document` is
/// recursive, and so is everything that walks one.
const MAX_READ_DEPTH: usize = 40;
/// Nodes nested deeper than this lose their structure and keep their text. A
/// footnote is two levels here and one for the reader.
const MAX_WRITE_DEPTH: usize = 80;

/// The declarations of a `style` parameter, as `(property, value)`.
fn declarations(style: &str) -> impl Iterator<Item = (&str, &str)> {
    style.split(';').filter_map(|declaration| {
        let (property, value) = declaration.split_once(':')?;
        Some((property.trim(), value.trim()))
    })
}
