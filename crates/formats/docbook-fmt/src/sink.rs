//! What the tokenizer reports to.

use std::borrow::Cow;

use crate::ast::{Attribute, Span, XmlDecl};

/// Receives the parts of a document in order, each with the source bytes it
/// covers.
pub(crate) trait Sink<'a> {
    fn decl(&mut self, decl: XmlDecl, span: Span);
    fn doctype(&mut self, content: Cow<'a, str>, span: Span);
    fn instruction(&mut self, target: Cow<'a, str>, data: Cow<'a, str>, span: Span);
    fn start(&mut self, name: Cow<'a, str>, attrs: Vec<Attribute>, span: Span);
    fn empty(&mut self, name: Cow<'a, str>, attrs: Vec<Attribute>, span: Span);
    /// The innermost open element ends. The span is empty if it has no end
    /// tag.
    fn end(&mut self, name: Cow<'a, str>, span: Span);
    fn text(&mut self, content: Cow<'a, str>, span: Span);
    fn cdata(&mut self, content: Cow<'a, str>, span: Span);
    fn comment(&mut self, content: Cow<'a, str>, span: Span);
    fn entity(&mut self, name: Cow<'a, str>, expansion: Option<Cow<'a, str>>, span: Span);
}
