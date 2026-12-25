//! Parsing `<!ENTITY ...>` declarations out of a DTD internal subset.
//!
//! This is deliberately **not** a DTD validator: `<!ELEMENT>`, `<!ATTLIST>`
//! and `<!NOTATION>` declarations are recognized only well enough to be
//! skipped correctly (respecting quoted literals so an embedded `>` doesn't
//! end the declaration early); their content is discarded. Only entity
//! name -> replacement-text mappings are retained.

use std::collections::HashMap;
use std::fmt;

use crate::reference::{Piece, Pieces, name_len, predefined};

/// A single `<!ENTITY ...>` declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityDecl {
    /// The entity name, without the leading `&`/`%` or trailing `;`.
    pub name: String,
    pub kind: EntityDeclKind,
}

/// What an entity declaration resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityDeclKind {
    /// `<!ENTITY name "literal text">` — the replacement text is fully
    /// known. Numeric character references (`&#60;`, `&#x3C;`) inside the
    /// literal have already been expanded to the characters they denote;
    /// nested general-entity references (`&other;`) are left as-is (per the
    /// XML spec, general entity references inside an entity's literal value
    /// are *not* expanded at declaration time — only when the entity itself
    /// is later referenced in document content). [`crate::EntityResolver`]
    /// performs that recursive expansion at resolve time.
    Internal(String),
    /// `<!ENTITY name SYSTEM "uri">` or
    /// `<!ENTITY name PUBLIC "pubid" "uri">` — an external entity. Its
    /// replacement text lives in a file this crate does not fetch (no
    /// network or filesystem access), so it cannot be resolved to text;
    /// [`EntityDeclKind::External`] still records the identifiers so a
    /// caller can decide to fetch it themselves if they want to.
    External {
        public_id: Option<String>,
        system_id: String,
        /// Set for unparsed external entities: `<!ENTITY name SYSTEM "uri" NDATA notation>`.
        ndata: Option<String>,
    },
}

/// A parse diagnostic: something in the internal subset that didn't fit the
/// narrow entity-declaration grammar this parser understands. Never fatal —
/// [`DtdEntities::parse_subset`]/[`DtdEntities::parse_doctype`] always
/// return a best-effort result alongside the diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    /// Byte offset into the subset text the diagnostic pertains to. For a
    /// problem inside a parameter entity's replacement text, the offset of
    /// the reference in the subset that led to it.
    pub offset: usize,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at byte {}: {}", self.offset, self.message)
    }
}

/// The entity declarations parsed out of one document's DTD internal
/// subset: a name -> declaration map for general entities (the `&name;`
/// kind used in document content) and a separate one for parameter entities
/// (the `%name;` kind used only within the DTD itself).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DtdEntities {
    general: HashMap<String, EntityDecl>,
    parameter: HashMap<String, EntityDecl>,
}

impl DtdEntities {
    /// An empty set — no document-declared entities. Useful as a base case
    /// for documents with no DOCTYPE or no internal subset.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Look up a general entity (`&name;`) declared in the document's
    /// internal subset.
    pub fn get(&self, name: &str) -> Option<&EntityDecl> {
        self.general.get(name)
    }

    /// Look up a parameter entity (`%name;`) declared in the document's
    /// internal subset. Parameter entities are DTD-internal macros, not
    /// something document content ever references directly, but they're
    /// exposed for callers building their own DTD tooling on top of this
    /// crate.
    pub fn get_parameter(&self, name: &str) -> Option<&EntityDecl> {
        self.parameter.get(name)
    }

    /// Iterate all declared general entities.
    pub fn iter(&self) -> impl Iterator<Item = &EntityDecl> {
        self.general.values()
    }

    /// Iterate all declared parameter entities.
    pub fn iter_parameters(&self) -> impl Iterator<Item = &EntityDecl> {
        self.parameter.values()
    }

    pub fn len(&self) -> usize {
        self.general.len()
    }

    pub fn is_empty(&self) -> bool {
        self.general.is_empty()
    }

    /// Parse entity declarations out of a full `DOCTYPE` declaration's text
    /// — everything between `<!DOCTYPE` and the closing `>`, *not* including
    /// those delimiters. This is the substring `quick-xml`'s
    /// `Event::DocType` (and equivalents in other XML libraries) hands you.
    ///
    /// If the DOCTYPE has no internal subset (no `[...]`, e.g.
    /// `<!DOCTYPE book SYSTEM "docbookx.dtd">`), returns an empty
    /// [`DtdEntities`] with no diagnostics — that is a completely normal
    /// document shape, not an error. A subset whose `]` is missing is parsed
    /// up to the end of the text, with a diagnostic.
    pub fn parse_doctype(doctype: &str) -> (Self, Vec<Diagnostic>) {
        let Some((subset, closed)) = extract_internal_subset(doctype) else {
            return (Self::empty(), Vec::new());
        };
        let (out, mut diagnostics) = Self::parse_subset(subset);
        if !closed {
            diagnostics.push(Diagnostic {
                message: "internal subset has no closing ']'".into(),
                offset: subset.len(),
            });
        }
        (out, diagnostics)
    }

    /// Parse entity declarations out of an already-isolated internal
    /// subset: the content between the `[` and `]` of a DOCTYPE
    /// declaration, brackets not included.
    ///
    /// Parameter-entity references are expanded up to a nesting depth of 64
    /// and a total of 1 MiB plus the subset's length. Where a limit stops
    /// expansion, a diagnostic says so, as the result may then lack
    /// declarations.
    pub fn parse_subset(subset: &str) -> (Self, Vec<Diagnostic>) {
        let mut parser = SubsetParser {
            out: Self::empty(),
            diagnostics: Vec::new(),
            expanding: Vec::new(),
            reference_offset: 0,
            budget: Some(PARAMETER_EXPANSION_ALLOWANCE + subset.len()),
        };
        parser.parse(subset);
        (parser.out, parser.diagnostics)
    }
}

const MAX_PARAMETER_EXPANSION_DEPTH: usize = 64;
const PARAMETER_EXPANSION_ALLOWANCE: usize = 1 << 20;

/// Find the internal subset within a DOCTYPE declaration's text, and whether
/// its `]` is there. Brackets in quoted literals, comments and processing
/// instructions don't count, nor do quotes in the latter two.
fn extract_internal_subset(doctype: &str) -> Option<(&str, bool)> {
    let mut quote = None;
    let start = 1 + doctype.bytes().position(|b| {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None => return b == b'[',
        }
        false
    })?;
    let subset = &doctype[start..];
    let mut cursor = Cursor::new(subset);
    loop {
        match cursor.peek() {
            None => return Some((subset, false)),
            Some(b']') => return Some((&subset[..cursor.pos], true)),
            Some(b'<') => match cursor.markup() {
                Some(markup) => {
                    if cursor.skip_markup(markup).is_none() {
                        return Some((subset, false));
                    }
                }
                None => cursor.advance(1),
            },
            Some(_) => {
                cursor.take_while(|b| b != b']' && b != b'<');
            }
        }
    }
}

/// What can start with `<` in a DTD.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Markup {
    Comment,
    ProcessingInstruction,
    /// `<![INCLUDE[...]]>` or `<![IGNORE[...]]>`
    ConditionalSection,
    EntityDeclaration,
    OtherDeclaration,
}

impl Markup {
    fn describe(self) -> &'static str {
        match self {
            Markup::Comment => "comment",
            Markup::ProcessingInstruction => "processing instruction",
            Markup::ConditionalSection => "conditional section",
            Markup::EntityDeclaration | Markup::OtherDeclaration => "markup declaration",
        }
    }
}

struct SubsetParser {
    out: DtdEntities,
    diagnostics: Vec<Diagnostic>,
    /// The parameter entities whose replacement text is being parsed,
    /// outermost first.
    expanding: Vec<String>,
    /// Where the reference to the outermost of them is in the subset.
    reference_offset: usize,
    /// How many more bytes of parameter-entity replacement text may be
    /// parsed. Nested references could otherwise multiply without bound.
    /// `None` once a reference exceeded it; no more are expanded then.
    budget: Option<usize>,
}

impl SubsetParser {
    /// `offset` is into the text being parsed.
    fn diagnose(&mut self, message: impl Into<String>, offset: usize) {
        let diagnostic = Diagnostic {
            message: message.into(),
            offset: if self.expanding.is_empty() {
                offset
            } else {
                self.reference_offset
            },
        };
        // Repeated references in an expansion would all report the same.
        if self.diagnostics.last() != Some(&diagnostic) {
            self.diagnostics.push(diagnostic);
        }
    }

    /// Parse the declarations in `text`: the subset, or the replacement text
    /// of the last of `expanding`.
    fn parse(&mut self, text: &str) {
        let mut cursor = Cursor::new(text);
        while let Some(()) = cursor.skip_whitespace_and_check_more() {
            let start = cursor.pos;
            if let Some(markup) = cursor.markup() {
                if markup == Markup::EntityDeclaration {
                    if self.entity_declaration(&mut cursor) {
                        continue;
                    }
                    // Best-effort recovery: skip to the next unquoted '>'.
                    if cursor.skip_to_unquoted_close().is_none() {
                        return;
                    }
                    continue;
                }
                if markup == Markup::ConditionalSection {
                    self.diagnose(
                        "conditional section, not allowed in an internal subset; skipped",
                        start,
                    );
                }
                if cursor.skip_markup(markup).is_none() {
                    self.diagnose(
                        format!("unterminated {} in internal subset", markup.describe()),
                        start,
                    );
                    return;
                }
            } else if let Some(name) = cursor.take_parameter_reference() {
                self.expand_parameter_reference(name, start);
            } else {
                // Something we don't recognize (stray text, a malformed
                // %-reference, etc). Skip to where something else may start.
                let found = cursor.peek_str(16);
                cursor.advance(1);
                cursor.take_while(|b| !b.is_ascii_whitespace() && b != b'<' && b != b'%');
                self.diagnose(
                    format!("unrecognized content in internal subset: {found:?}"),
                    start,
                );
            }
        }
    }

    /// Parse and record the entity declaration at `cursor`. False if it is
    /// malformed; the cursor is then somewhere inside it.
    fn entity_declaration(&mut self, cursor: &mut Cursor<'_>) -> bool {
        let start = cursor.pos;
        cursor.advance("<!ENTITY".len());
        let decl = match parse_entity_decl(cursor) {
            Ok(decl) => decl,
            Err(message) => {
                self.diagnose(message, start);
                return false;
            }
        };
        for warning in decl.warnings {
            self.diagnose(warning, start);
        }
        let entry = EntityDecl {
            name: decl.name,
            kind: decl.kind,
        };
        let declared = if decl.is_parameter {
            &mut self.out.parameter
        } else {
            &mut self.out.general
        };
        declared.entry(entry.name.clone()).or_insert(entry);
        true
    }

    /// Parse the declarations that `%name;` stands for. A document may
    /// assemble its entity sets from several parameter entities.
    fn expand_parameter_reference(&mut self, name: &str, offset: usize) {
        let value = match self.out.parameter.get(name).map(|decl| &decl.kind) {
            Some(EntityDeclKind::Internal(value)) => value,
            Some(EntityDeclKind::External { system_id, .. }) => {
                // Cut short, as every reference repeats it.
                let system_id = Cursor::new(system_id).peek_str(200);
                let message = format!(
                    "parameter entity '%{name};' references external subset '{system_id}', which was not fetched; entities it may declare are not included"
                );
                return self.diagnose(message, offset);
            }
            None => {
                let message = format!("parameter entity '%{name};' referenced but not declared");
                return self.diagnose(message, offset);
            }
        };
        if self.expanding.iter().any(|open| open == name) {
            let message = format!("parameter entity '%{name};' not expanded: it refers to itself");
            return self.diagnose(message, offset);
        }
        if self.expanding.len() >= MAX_PARAMETER_EXPANSION_DEPTH {
            let message = format!(
                "parameter entity '%{name};' not expanded: maximum expansion depth ({MAX_PARAMETER_EXPANSION_DEPTH}) reached"
            );
            return self.diagnose(message, offset);
        }
        let Some(budget) = self.budget else {
            // Already reported.
            return;
        };
        self.budget = budget.checked_sub(value.len());
        if self.budget.is_none() {
            let message = format!(
                "parameter entity '%{name};' not expanded, nor any referenced after it: the subset's parameter entities expand to too much text"
            );
            return self.diagnose(message, offset);
        }
        let value = value.clone();
        if self.expanding.is_empty() {
            self.reference_offset = offset;
        }
        self.expanding.push(name.to_string());
        self.parse(&value);
        self.expanding.pop();
    }
}

struct ParsedEntityDecl {
    name: String,
    is_parameter: bool,
    kind: EntityDeclKind,
    /// Problems that don't keep the declaration from being understood.
    warnings: Vec<String>,
}

fn parse_entity_decl(cursor: &mut Cursor<'_>) -> Result<ParsedEntityDecl, String> {
    cursor.skip_ws();
    let is_parameter = if cursor.peek() == Some(b'%') {
        cursor.advance(1);
        cursor.skip_ws();
        true
    } else {
        false
    };
    let name = cursor.take_name();
    if name.is_empty() {
        return Err("<!ENTITY declaration missing a name".into());
    }
    let name = name.to_string();
    cursor.skip_ws();

    let mut warnings = Vec::new();
    let kind = if cursor.starts_with("SYSTEM") || cursor.starts_with("PUBLIC") {
        let is_public = cursor.starts_with("PUBLIC");
        cursor.advance(if is_public {
            "PUBLIC".len()
        } else {
            "SYSTEM".len()
        });
        cursor.skip_ws();
        let public_id = if is_public {
            Some(cursor.take_quoted_literal("PUBLIC identifier")?)
        } else {
            None
        };
        if is_public {
            cursor.skip_ws();
        }
        let system_id = cursor.take_quoted_literal("SYSTEM literal")?;
        cursor.skip_ws();
        let ndata = if !is_parameter && cursor.starts_with("NDATA") {
            cursor.advance("NDATA".len());
            cursor.skip_ws();
            let n = cursor.take_name();
            if n.is_empty() {
                return Err("NDATA missing a notation name".into());
            }
            Some(n.to_string())
        } else {
            None
        };
        EntityDeclKind::External {
            public_id,
            system_id,
            ndata,
        }
    } else if cursor.peek() == Some(b'"') || cursor.peek() == Some(b'\'') {
        let raw = cursor.take_quoted_literal("entity value")?;
        EntityDeclKind::Internal(replacement_text(&raw, &name, &mut warnings))
    } else {
        return Err(format!(
            "expected SYSTEM, PUBLIC, or a quoted literal after entity name '{name}'"
        ));
    };

    cursor.skip_ws();
    if cursor.peek() != Some(b'>') {
        return Err(format!(
            "expected '>' to close <!ENTITY {name} ...> declaration"
        ));
    }
    cursor.advance(1);

    if !is_parameter
        && let Some(c) = predefined(&name)
        && !declares_predefined(&kind, c)
    {
        warnings.push(format!(
            "declaration of the predefined entity '{name}' as something else; it keeps its meaning"
        ));
    }

    Ok(ParsedEntityDecl {
        name,
        is_parameter,
        kind,
        warnings,
    })
}

/// Whether `kind` is a declaration of the predefined entity for `c` that
/// section 4.6 allows: as the character, which `<` and `&` can't be, or as a
/// reference to it.
fn declares_predefined(kind: &EntityDeclKind, c: char) -> bool {
    let EntityDeclKind::Internal(value) = kind else {
        return false;
    };
    let mut pieces = Pieces::new(value);
    let matches = match pieces.next() {
        Some(Piece::Char(found)) => found == c,
        Some(Piece::Text(found)) => c != '<' && found.chars().eq([c]),
        _ => false,
    };
    matches && pieces.next().is_none()
}

/// The replacement text of an entity declared with the literal value
/// `literal` (section 4.5): character references are replaced now,
/// general-entity references only when the entity itself is referenced.
/// Malformed references stay as they are.
fn replacement_text(literal: &str, name: &str, warnings: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(literal.len());
    let mut stray_ampersand = false;
    for piece in Pieces::new(literal) {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Char(c) => out.push(c),
            Piece::Entity(entity) => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
            Piece::StrayAmpersand => {
                stray_ampersand = true;
                out.push('&');
            }
        }
    }
    if stray_ampersand {
        warnings.push(format!(
            "'&' that doesn't start a reference in the value of entity '{name}'; kept as text"
        ));
    }
    // Parameter-entity references can't be inside declarations in an
    // internal subset (section 2.8).
    if literal.contains('%') {
        warnings.push(format!(
            "'%' in the value of entity '{name}', not allowed in an internal subset; kept as text"
        ));
    }
    out
}

/// A minimal byte-oriented cursor over `&str` input. Kept private: this is
/// an implementation detail of the internal-subset scanner, not part of the
/// public API.
struct Cursor<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos.min(self.input.len())..]
    }

    fn peek(&self) -> Option<u8> {
        self.rest().as_bytes().first().copied()
    }

    fn peek_str(&self, max: usize) -> &'a str {
        let rest = self.rest();
        let end = rest
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take(max)
            .last()
            .unwrap_or(0);
        &rest[..end]
    }

    fn starts_with(&self, pat: &str) -> bool {
        self.rest().starts_with(pat)
    }

    fn advance(&mut self, n: usize) {
        // Advance by `n` bytes, but never split a UTF-8 char boundary.
        let rest = self.rest();
        let mut end = n.min(rest.len());
        while end < rest.len() && !rest.is_char_boundary(end) {
            end += 1;
        }
        self.pos += end;
    }

    fn skip_ws(&mut self) {
        let rest = self.rest();
        let trimmed = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        self.pos += rest.len() - trimmed.len();
    }

    /// Skips whitespace, then returns `Some(())` if there's still input left
    /// to parse, `None` at end of input. Drives the top-level parse loop.
    fn skip_whitespace_and_check_more(&mut self) -> Option<()> {
        self.skip_ws();
        if self.rest().is_empty() {
            None
        } else {
            Some(())
        }
    }

    /// What markup starts here, if any.
    fn markup(&self) -> Option<Markup> {
        [
            ("<!--", Markup::Comment),
            ("<?", Markup::ProcessingInstruction),
            ("<![", Markup::ConditionalSection),
            ("<!ENTITY", Markup::EntityDeclaration),
            ("<!", Markup::OtherDeclaration),
        ]
        .into_iter()
        .find_map(|(open, markup)| self.starts_with(open).then_some(markup))
    }

    /// Skip the markup starting here, which is a `markup`. `None` if it
    /// doesn't end.
    fn skip_markup(&mut self, markup: Markup) -> Option<()> {
        // The end can't overlap the start: `<!-->` is no complete comment.
        let (open, close) = match markup {
            Markup::Comment => ("<!--", "-->"),
            Markup::ProcessingInstruction => ("<?", "?>"),
            Markup::ConditionalSection => ("<![", "]]>"),
            Markup::EntityDeclaration | Markup::OtherDeclaration => {
                return self.skip_to_unquoted_close();
            }
        };
        self.advance(open.len());
        self.skip_through(close)
    }

    /// Take `%name;`, giving the name. Takes nothing if that isn't here.
    fn take_parameter_reference(&mut self) -> Option<&'a str> {
        let after = self.rest().strip_prefix('%')?;
        let name = &after[..name_len(after)];
        if name.is_empty() || !after[name.len()..].starts_with(';') {
            return None;
        }
        self.advance(name.len() + 2);
        Some(name)
    }

    fn skip_through(&mut self, end_marker: &str) -> Option<()> {
        let rest = self.rest();
        let idx = rest.find(end_marker)?;
        self.pos += idx + end_marker.len();
        Some(())
    }

    /// Skip a `<!...>` style declaration to its closing unquoted `>`.
    fn skip_to_unquoted_close(&mut self) -> Option<()> {
        let bytes = self.rest().as_bytes();
        let mut in_quote: Option<u8> = None;
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            match in_quote {
                Some(q) => {
                    if b == q {
                        in_quote = None;
                    }
                }
                None => match b {
                    b'"' | b'\'' => in_quote = Some(b),
                    b'>' => {
                        self.pos += i + 1;
                        return Some(());
                    }
                    _ => {}
                },
            }
            i += 1;
        }
        None
    }

    fn take_while(&mut self, mut pred: impl FnMut(u8) -> bool) -> &'a str {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let mut i = 0;
        while i < bytes.len() && pred(bytes[i]) {
            i += 1;
        }
        self.pos += i;
        &rest[..i]
    }

    /// XML `Name` production, approximated: anything up to the next
    /// whitespace or delimiter. Good enough for entity/notation names, which
    /// in practice are always ASCII-ish identifiers.
    fn take_name(&mut self) -> &'a str {
        self.take_while(|b| {
            !b.is_ascii_whitespace() && b != b'>' && b != b'"' && b != b'\'' && b != b';'
        })
    }

    fn take_quoted_literal(&mut self, what: &str) -> Result<String, String> {
        let quote = match self.peek() {
            Some(q @ (b'"' | b'\'')) => q,
            _ => return Err(format!("expected quoted {what}")),
        };
        self.advance(1);
        let rest = self.rest();
        let idx = rest
            .as_bytes()
            .iter()
            .position(|&b| b == quote)
            .ok_or_else(|| format!("unterminated {what}"))?;
        let content = rest[..idx].to_string();
        self.pos += idx + 1;
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_internal_entity() {
        let (entities, diags) = DtdEntities::parse_subset(r#"<!ENTITY foo "bar">"#);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("foo"),
            Some(&EntityDecl {
                name: "foo".into(),
                kind: EntityDeclKind::Internal("bar".into()),
            })
        );
    }

    #[test]
    fn expands_numeric_char_refs_in_literal() {
        let (entities, diags) = DtdEntities::parse_subset(r#"<!ENTITY copy "&#169; company">"#);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("copy").unwrap().kind,
            EntityDeclKind::Internal("\u{a9} company".into())
        );
    }

    #[test]
    fn expands_hex_numeric_char_refs() {
        let (entities, _) = DtdEntities::parse_subset(r#"<!ENTITY x "&#x41;">"#);
        assert_eq!(
            entities.get("x").unwrap().kind,
            EntityDeclKind::Internal("A".into())
        );
    }

    #[test]
    fn leaves_nested_general_entity_refs_unexpanded() {
        let (entities, _) = DtdEntities::parse_subset(r#"<!ENTITY a "x &b; y">"#);
        assert_eq!(
            entities.get("a").unwrap().kind,
            EntityDeclKind::Internal("x &b; y".into())
        );
    }

    #[test]
    fn parses_system_external_entity() {
        let (entities, diags) = DtdEntities::parse_subset(r#"<!ENTITY foo SYSTEM "foo.xml">"#);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("foo").unwrap().kind,
            EntityDeclKind::External {
                public_id: None,
                system_id: "foo.xml".into(),
                ndata: None,
            }
        );
    }

    #[test]
    fn parses_public_external_entity() {
        let (entities, diags) = DtdEntities::parse_subset(
            r#"<!ENTITY foo PUBLIC "-//Example//TEXT foo//EN" "foo.xml">"#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("foo").unwrap().kind,
            EntityDeclKind::External {
                public_id: Some("-//Example//TEXT foo//EN".into()),
                system_id: "foo.xml".into(),
                ndata: None,
            }
        );
    }

    #[test]
    fn parses_unparsed_ndata_entity() {
        let (entities, diags) =
            DtdEntities::parse_subset(r#"<!ENTITY logo SYSTEM "logo.gif" NDATA gif>"#);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("logo").unwrap().kind,
            EntityDeclKind::External {
                public_id: None,
                system_id: "logo.gif".into(),
                ndata: Some("gif".into()),
            }
        );
    }

    #[test]
    fn skips_comments_and_other_declarations() {
        let (entities, diags) = DtdEntities::parse_subset(
            r#"
            <!-- a comment with a > inside -->
            <!ELEMENT foo (#PCDATA)>
            <!ATTLIST foo bar CDATA #IMPLIED>
            <!ENTITY real "value">
            "#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(entities.len(), 1);
        assert_eq!(
            entities.get("real").unwrap().kind,
            EntityDeclKind::Internal("value".into())
        );
    }

    #[test]
    fn skips_attlist_with_gt_inside_quoted_default() {
        let (entities, diags) =
            DtdEntities::parse_subset(r#"<!ATTLIST foo bar CDATA "a > b"><!ENTITY real "value">"#);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("real").unwrap().kind,
            EntityDeclKind::Internal("value".into())
        );
    }

    #[test]
    fn parameter_entities_tracked_separately_from_general() {
        let (entities, diags) =
            DtdEntities::parse_subset(r#"<!ENTITY % pe "value"><!ENTITY ge "other">"#);
        assert!(diags.is_empty(), "{diags:?}");
        assert!(entities.get("pe").is_none());
        assert!(entities.get_parameter("pe").is_some());
        assert!(entities.get("ge").is_some());
    }

    #[test]
    fn expands_internal_parameter_entity_reference() {
        let (entities, diags) = DtdEntities::parse_subset(
            r#"<!ENTITY % common "<!ENTITY foo 'bar'><!ENTITY baz 'qux'>"> %common;"#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("foo").unwrap().kind,
            EntityDeclKind::Internal("bar".into())
        );
        assert_eq!(
            entities.get("baz").unwrap().kind,
            EntityDeclKind::Internal("qux".into())
        );
    }

    #[test]
    fn external_parameter_entity_reference_is_diagnosed_not_fetched() {
        let (entities, diags) = DtdEntities::parse_subset(
            r#"<!ENTITY % isolat1 PUBLIC "ISO 8879-1986//ENTITIES Added Latin 1//EN" "isolat1.ent"> %isolat1;"#,
        );
        assert!(entities.is_empty());
        assert_eq!(diags.len(), 1);
        assert!(diags[0].message.contains("isolat1.ent"));
    }

    #[test]
    fn parse_doctype_extracts_bracketed_subset() {
        let (entities, diags) = DtdEntities::parse_doctype(
            r#"book PUBLIC "-//OASIS//DTD DocBook XML V4.5//EN" "docbookx.dtd" [ <!ENTITY foo "bar"> ]"#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(
            entities.get("foo").unwrap().kind,
            EntityDeclKind::Internal("bar".into())
        );
    }

    #[test]
    fn parse_doctype_without_internal_subset_is_empty_no_diagnostics() {
        let (entities, diags) = DtdEntities::parse_doctype(r#"book SYSTEM "docbookx.dtd""#);
        assert!(entities.is_empty());
        assert!(diags.is_empty());
    }

    #[test]
    fn duplicate_declaration_keeps_first_per_xml_semantics() {
        // Per the XML spec, the first declaration of an entity is binding;
        // later redeclarations are ignored (not an error).
        let (entities, _) =
            DtdEntities::parse_subset(r#"<!ENTITY foo "first"><!ENTITY foo "second">"#);
        assert_eq!(
            entities.get("foo").unwrap().kind,
            EntityDeclKind::Internal("first".into())
        );
    }

    #[test]
    fn malformed_entity_declaration_produces_diagnostic_not_panic() {
        let (entities, diags) = DtdEntities::parse_subset(r#"<!ENTITY ><!ENTITY ok "value">"#);
        assert!(!diags.is_empty());
        assert_eq!(
            entities.get("ok").unwrap().kind,
            EntityDeclKind::Internal("value".into())
        );
    }

    fn internal(entities: &DtdEntities, name: &str) -> String {
        match entities.get(name).map(|decl| &decl.kind) {
            Some(EntityDeclKind::Internal(value)) => value.clone(),
            other => panic!("{name}: {other:?}"),
        }
    }

    #[test]
    fn self_referential_parameter_entity_terminates_with_diagnostic() {
        // The literal reference is reported when declared; the escaped one
        // is what makes a well-formed declaration recursive.
        for value in ["%a;%a;", "&#37;a;&#37;a;"] {
            let (entities, diags) = DtdEntities::parse_subset(&format!(
                r#"<!ENTITY % a "{value}"> %a; <!ENTITY after "x">"#
            ));
            assert!(
                diags.iter().any(|d| d.message.contains("refers to itself")),
                "{diags:?}"
            );
            assert_eq!(internal(&entities, "after"), "x");
        }
    }

    #[test]
    fn mutually_recursive_parameter_entities_terminate_with_diagnostic() {
        let (_, diags) = DtdEntities::parse_subset(
            r#"<!ENTITY % a "&#37;b;&#37;b;"><!ENTITY % b "&#37;a;&#37;a;"> %a;"#,
        );
        assert!(!diags.is_empty());
        assert!(diags.iter().all(|d| d.message.contains("refers to itself")));
    }

    #[test]
    fn multiplying_parameter_entities_hit_a_reported_limit() {
        let mut subset = String::from("<!ENTITY % e0 ' '>");
        for i in 1..60 {
            let p = i - 1;
            subset.push_str(&format!("<!ENTITY % e{i} '&#37;e{p};&#37;e{p};'>"));
        }
        subset.push_str("%e59; <!ENTITY after 'x'>");
        let (entities, diags) = DtdEntities::parse_subset(&subset);
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert!(diags[0].message.contains("too much text"));
        assert_eq!(diags[0].offset, subset.find("%e59;").unwrap());
        assert_eq!(internal(&entities, "after"), "x");
    }

    #[test]
    fn deep_parameter_entities_hit_a_reported_limit() {
        let mut subset = String::from("<!ENTITY % e0 '<!ENTITY deep \"x\">'>");
        for i in 1..100 {
            subset.push_str(&format!("<!ENTITY % e{i} '&#37;e{};'>", i - 1));
        }
        let (entities, diags) = DtdEntities::parse_subset(&format!("{subset}%e63;"));
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(internal(&entities, "deep"), "x");
        let (entities, diags) = DtdEntities::parse_subset(&format!("{subset}%e64;"));
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert!(diags[0].message.contains("maximum expansion depth"));
        assert!(entities.is_empty());
    }

    #[test]
    fn parameter_entity_can_be_referenced_repeatedly() {
        let (entities, diags) = DtdEntities::parse_subset(
            r#"<!ENTITY % in "<!ENTITY x 'y'>"><!ENTITY % out "&#37;in; &#37;in;"> %out; %in;"#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(internal(&entities, "x"), "y");
    }

    #[test]
    fn spec_appendix_d_examples() {
        let (entities, diags) = DtdEntities::parse_subset(
            r#"<!ELEMENT test (#PCDATA) >
            <!ENTITY % xx '&#37;zz;'>
            <!ENTITY % zz '&#60;!ENTITY tricky "error-prone" >' >
            %xx;"#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(internal(&entities, "tricky"), "error-prone");
    }

    #[test]
    fn percent_sign_without_a_reference_does_not_swallow_declarations() {
        for stray in ["%", "% x;", "%x", "%;"] {
            let (entities, diags) =
                DtdEntities::parse_subset(&format!(r#"{stray} <!ENTITY a "b"> <!ENTITY c "d">"#));
            assert!(!diags.is_empty(), "{stray}");
            assert_eq!(internal(&entities, "a"), "b");
        }
    }

    #[test]
    fn problems_in_an_expansion_are_located_at_the_reference() {
        let subset = r#"<!ENTITY % a "        junk">   %a;"#;
        let (_, diags) = DtdEntities::parse_subset(subset);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].offset, subset.find("%a;").unwrap());
    }

    #[test]
    fn parse_doctype_ignores_quotes_and_brackets_in_comments_and_instructions() {
        for before in ["<!-- don't ]> -->", "<?p isn't ]> ?>", "<!-- \" -->"] {
            let (entities, diags) = DtdEntities::parse_doctype(&format!(
                r#"a SYSTEM "it's[" [ {before} <!ENTITY e "]>'"> ] "#
            ));
            assert!(diags.is_empty(), "{diags:?}");
            assert_eq!(internal(&entities, "e"), "]>'");
        }
    }

    #[test]
    fn parse_doctype_reports_unclosed_subset() {
        let (entities, diags) = DtdEntities::parse_doctype(r#"a [ <!ENTITY e "x"> "#);
        assert_eq!(internal(&entities, "e"), "x");
        assert_eq!(diags.len(), 1);
        assert!(diags[0].message.contains("']'"));
    }

    #[test]
    fn comment_end_does_not_overlap_its_start() {
        let (entities, diags) = DtdEntities::parse_subset(
            r#"<!--> <!ENTITY a "x"> --> <?> <!ENTITY b "x"> ?> <!ENTITY c "x">"#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(entities.len(), 1);
        assert_eq!(internal(&entities, "c"), "x");
    }

    #[test]
    fn conditional_section_is_skipped_with_diagnostic() {
        let (entities, diags) =
            DtdEntities::parse_doctype(r#"a [ <![IGNORE[ <!ENTITY a "x"> ]]> <!ENTITY b "y"> ]"#);
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert!(entities.get("a").is_none());
        assert_eq!(internal(&entities, "b"), "y");
    }

    #[test]
    fn malformed_references_in_a_value_are_kept_and_reported() {
        for value in ["a & b", "&#0;", "&#+65;", "&#X41;", "100%", "%pe;"] {
            let (entities, diags) = DtdEntities::parse_subset(&format!(r#"<!ENTITY e "{value}">"#));
            assert_eq!(diags.len(), 1, "{value}: {diags:?}");
            assert_eq!(internal(&entities, "e"), value);
        }
    }

    #[test]
    fn redeclaring_a_predefined_entity_is_reported_if_it_differs() {
        // The declarations that section 4.6 gives.
        let (_, diags) = DtdEntities::parse_subset(
            r#"<!ENTITY lt "&#38;#60;"> <!ENTITY gt "&#62;"> <!ENTITY amp "&#38;#38;">
            <!ENTITY apos "&#39;"> <!ENTITY quot "&#34;">"#,
        );
        assert!(diags.is_empty(), "{diags:?}");
        for wrong in [
            "<!ENTITY lt '&#60;'>",
            "<!ENTITY gt 'x'>",
            "<!ENTITY amp SYSTEM 'x'>",
        ] {
            assert_eq!(DtdEntities::parse_subset(wrong).1.len(), 1, "{wrong}");
        }
    }

    #[test]
    fn long_malformed_input_takes_linear_time() {
        let n = 1 << 20;
        let (_, diags) = DtdEntities::parse_subset(&format!("<!ENTITY a '{}'>", "&#".repeat(n)));
        assert_eq!(diags.len(), 1);
        let (_, diags) = DtdEntities::parse_subset(&"x".repeat(n));
        assert_eq!(diags.len(), 1);
    }

    #[test]
    fn long_system_id_is_not_repeated_in_full() {
        let subset = format!(
            "<!ENTITY % a SYSTEM '{}'> {}",
            "x".repeat(1 << 16),
            "%a;".repeat(1000)
        );
        let (_, diags) = DtdEntities::parse_subset(&subset);
        assert_eq!(diags.len(), 1000);
        assert!(diags.iter().all(|d| d.message.len() < 1000));
    }
}
