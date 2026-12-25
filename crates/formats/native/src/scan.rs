//! The grammar's state machine, shared by `parse`, `events` and
//! `StreamingParser`.
//!
//! ```text
//! document  = "Document" "{" section* "}"
//! section   = "content:" node | "metadata:" "{" props "}"
//!           | "resources:" ( "{" resource* "}" | "[" resource* "]" ) | node
//! resource  = "Resource" "{" props "}"
//! node      = name "(" [ "{" props "}" ] ")" [ "[" node* "]" ]
//! props     = [ name ":" value ( [","] name ":" value )* [","] ]
//! value     = string | integer | float | "true" | "false"
//!           | "[" values "]" | "{" props "}"
//! name      = word | string
//! ```
//!
//! What does not fit is kept as something that does, so that it survives being
//! written and read again. An unexpected token becomes a `raw_inline` node of
//! format `native` between nodes, a property with an empty name between
//! properties, a resource with such a property between resources, and a string
//! in a list. This includes tokens before the header. Whatever is open at the end of input is closed.

use crate::lex::{Lexer, Text, Token, TokenKind};

const BOM: &[u8] = b"\xef\xbb\xbf";

pub(crate) trait Sink {
    fn start_document(&mut self, bom: bool);
    fn end_document(&mut self);
    fn start_metadata(&mut self, start: usize);
    fn end_metadata(&mut self, end: usize);
    fn start_resources(&mut self, start: usize);
    fn end_resources(&mut self, end: usize);
    fn start_resource(&mut self, start: usize);
    fn end_resource(&mut self, end: usize);
    fn start_node(&mut self, kind: Text, start: usize);
    fn end_node(&mut self, end: usize);
    fn key(&mut self, key: Text, start: usize);
    fn string(&mut self, value: Text, end: usize);
    fn int(&mut self, value: i64, end: usize);
    fn float(&mut self, value: f64, end: usize);
    fn bool(&mut self, value: bool, end: usize);
    fn start_list(&mut self);
    fn end_list(&mut self, end: usize);
    fn start_map(&mut self);
    fn end_map(&mut self, end: usize);
    /// Not a construct: `start..end` is malformed.
    fn problem(&mut self, _code: &'static str, _message: &'static str, _start: usize, _end: usize) {
    }
}

/// An open construct.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    Metadata,
    Resources {
        close: u8,
    },
    Resource,
    Node,
    /// The braces in a node's parentheses.
    NodeProps,
    List,
    Map,
}

#[derive(Clone, Copy)]
enum Section {
    Metadata,
    Resources,
}

/// What comes next. `name` is a token read but not reported yet, because the
/// token after it decides what it is.
#[derive(Clone, Copy)]
enum Expect {
    DocumentStart,
    Header,
    HeaderBrace,
    /// A node, or at the top level a section.
    Node,
    /// `(`, or `:` after a section's name.
    AfterName {
        name: Token,
    },
    SectionOpen {
        section: Section,
        name: Token,
    },
    /// `{` or `)`.
    NodeHead,
    /// `[` if the node has children.
    NodeTail,
    Resource,
    ResourceOpen {
        name: Token,
    },
    Key,
    Colon {
        name: Token,
    },
    Value,
    Nothing,
}

pub(crate) struct Scanner {
    lexer: Lexer,
    token: Option<Token>,
    expect: Expect,
    stack: Vec<Frame>,
    /// `Document {` has been read.
    header_seen: bool,
    /// The document's closing brace has been read.
    closed: bool,
    /// The first call to `close` has reported a missing brace, if any.
    end_reported: bool,
    /// End of the last token used.
    end: usize,
}

impl Scanner {
    pub fn new() -> Self {
        Scanner {
            lexer: Lexer::new(),
            token: None,
            expect: Expect::DocumentStart,
            stack: Vec::new(),
            header_seen: false,
            closed: false,
            end_reported: false,
            end: 0,
        }
    }

    /// Forget everything already reported; the caller removes that many bytes
    /// from the front of its buffer. Only valid after `advance` returned
    /// `false`.
    pub fn compact(&mut self) -> usize {
        let consumed = match &self.expect {
            Expect::AfterName { name }
            | Expect::SectionOpen { name, .. }
            | Expect::ResourceOpen { name }
            | Expect::Colon { name } => name.start,
            _ => self.lexer.start(),
        };
        if let Expect::AfterName { name }
        | Expect::SectionOpen { name, .. }
        | Expect::ResourceOpen { name }
        | Expect::Colon { name } = &mut self.expect
        {
            name.start -= consumed;
            name.end -= consumed;
        }
        self.lexer.rebase(consumed);
        self.end = self.end.saturating_sub(consumed);
        consumed
    }

    /// Take one token and report what it begins or ends to `sink`. `false` if
    /// more input is needed (`!eof`) or the document has ended.
    pub fn advance<S: Sink>(&mut self, buf: &[u8], eof: bool, sink: &mut S) -> bool {
        match self.expect {
            Expect::Nothing => return false,
            Expect::DocumentStart => {
                let bom = buf.starts_with(BOM);
                if !bom && !eof && BOM.starts_with(buf) {
                    return false;
                }
                if bom {
                    self.lexer.skip(BOM.len());
                }
                self.expect = Expect::Header;
                sink.start_document(bom);
                return true;
            }
            _ => {}
        }
        if self.token.is_none() {
            self.token = self.lexer.next(buf, eof);
            if let Some(token) = self.token
                && matches!(token.kind, TokenKind::Str { closed: false, .. })
            {
                problem(
                    sink,
                    token,
                    "native::unclosed-string",
                    "string is not closed",
                );
            }
        }
        match self.token {
            Some(token) => {
                if self.accept(token, buf, sink) {
                    self.token = None;
                    self.end = token.end;
                }
            }
            None if eof => self.close(sink),
            None => return false,
        }
        true
    }

    /// Advance by one token. Returns whether it was used; if not, the state
    /// has changed and the token is to be tried again.
    fn accept<S: Sink>(&mut self, token: Token, buf: &[u8], sink: &mut S) -> bool {
        let punct = match token.kind {
            TokenKind::Punct(byte) => byte,
            _ => 0,
        };
        let is_name = matches!(token.kind, TokenKind::Word | TokenKind::Str { .. });
        let is_word = |name: Token, word: &[u8]| {
            name.kind == TokenKind::Word && &buf[name.start..name.end] == word
        };
        match self.expect {
            Expect::Header => {
                self.expect = Expect::HeaderBrace;
                if is_word(token, b"Document") {
                    return true;
                }
                problem(sink, token, "native::no-header", "expected `Document {`");
                self.expect = Expect::Node;
                false
            }
            Expect::HeaderBrace => {
                self.expect = Expect::Node;
                self.header_seen = punct == b'{';
                if punct != b'{' {
                    problem(sink, token, "native::no-header", "expected `{`");
                }
                punct == b'{'
            }
            Expect::Node => {
                match punct {
                    b']' if !self.stack.is_empty() => {
                        self.stack.pop();
                        sink.end_node(token.end);
                    }
                    b'}' if self.stack.is_empty() && !self.closed => self.closed = true,
                    b',' => problem(
                        sink,
                        token,
                        "native::unexpected-token",
                        "nodes are not separated by commas",
                    ),
                    _ if is_name => self.expect = Expect::AfterName { name: token },
                    _ => raw_node(sink, token),
                }
                true
            }
            Expect::AfterName { name } => {
                if punct == b'(' {
                    sink.start_node(name.text(), name.start);
                    self.stack.push(Frame::Node);
                    self.expect = Expect::NodeHead;
                    return true;
                }
                self.expect = Expect::Node;
                if punct == b'{'
                    && self.stack.is_empty()
                    && !self.header_seen
                    && is_word(name, b"Document")
                {
                    self.header_seen = true;
                    self.closed = false;
                    return true;
                }
                if punct == b':' && self.stack.is_empty() {
                    if is_word(name, b"content") {
                        return true;
                    }
                    let section = if is_word(name, b"metadata") {
                        Some(Section::Metadata)
                    } else if is_word(name, b"resources") {
                        Some(Section::Resources)
                    } else {
                        None
                    };
                    if let Some(section) = section {
                        let name = Token {
                            end: token.end,
                            ..name
                        };
                        self.expect = Expect::SectionOpen { section, name };
                        return true;
                    }
                }
                raw_node(sink, name);
                false
            }
            Expect::SectionOpen { section, name } => {
                match (section, punct) {
                    (Section::Metadata, b'{') => {
                        self.stack.push(Frame::Metadata);
                        self.expect = Expect::Key;
                        sink.start_metadata(name.start);
                    }
                    (Section::Resources, b'{' | b'[') => {
                        let close = if punct == b'{' { b'}' } else { b']' };
                        self.stack.push(Frame::Resources { close });
                        self.expect = Expect::Resource;
                        sink.start_resources(name.start);
                    }
                    _ => {
                        self.expect = Expect::Node;
                        raw_node(sink, name);
                        return false;
                    }
                }
                true
            }
            Expect::NodeHead => {
                match punct {
                    b'{' => {
                        self.stack.push(Frame::NodeProps);
                        self.expect = Expect::Key;
                    }
                    b')' => self.expect = Expect::NodeTail,
                    _ => raw_prop(sink, token),
                }
                true
            }
            Expect::NodeTail => {
                self.expect = Expect::Node;
                if punct != b'[' {
                    self.stack.pop();
                    sink.end_node(self.end);
                }
                punct == b'['
            }
            Expect::Resource => {
                if self.stack.last() == Some(&Frame::Resources { close: punct }) {
                    self.stack.pop();
                    self.expect = Expect::Node;
                    sink.end_resources(token.end);
                } else if is_word(token, b"Resource") {
                    self.expect = Expect::ResourceOpen { name: token };
                } else if punct != b',' {
                    raw_resource(sink, token);
                }
                true
            }
            Expect::ResourceOpen { name } => {
                if punct == b'{' {
                    self.stack.push(Frame::Resource);
                    self.expect = Expect::Key;
                    sink.start_resource(name.start);
                } else {
                    self.expect = Expect::Resource;
                    raw_resource(sink, name);
                }
                punct == b'{'
            }
            Expect::Key => {
                match punct {
                    b'}' => self.close_props(token.end, sink),
                    b',' => {}
                    _ if is_name => self.expect = Expect::Colon { name: token },
                    _ => raw_prop(sink, token),
                }
                true
            }
            Expect::Colon { name } => {
                sink.key(name.text(), name.start);
                if punct == b':' {
                    self.expect = Expect::Value;
                } else {
                    self.missing_value(name.end, sink);
                }
                punct == b':'
            }
            Expect::Value => self.value(token, punct, buf, sink),
            Expect::DocumentStart | Expect::Nothing => true,
        }
    }

    fn value<S: Sink>(&mut self, token: Token, punct: u8, buf: &[u8], sink: &mut S) -> bool {
        let in_list = self.stack.last() == Some(&Frame::List);
        match (token.kind, punct) {
            (TokenKind::Str { .. }, _) => sink.string(token.text(), token.end),
            (TokenKind::Word, _) => scalar(sink, token, buf),
            (_, b'[') => {
                self.stack.push(Frame::List);
                sink.start_list();
                return true;
            }
            (_, b'{') => {
                self.stack.push(Frame::Map);
                self.expect = Expect::Key;
                sink.start_map();
                return true;
            }
            (_, b']') if in_list => {
                self.stack.pop();
                sink.end_list(token.end);
                self.after_value();
                return true;
            }
            (_, b',') if in_list => return true,
            // Something no value starts with. Ends the property if it may
            // belong to what encloses it.
            (TokenKind::Punct(_), _) if !in_list => {
                self.missing_value(self.end, sink);
                return false;
            }
            _ => {
                unexpected(sink, token);
                sink.string(token.source(), token.end);
            }
        }
        self.after_value();
        true
    }

    /// The end of input closes one open construct.
    fn close<S: Sink>(&mut self, sink: &mut S) {
        let end = self.end;
        if !self.end_reported && !(self.closed && self.stack.is_empty()) {
            sink.problem(
                "native::unexpected-end",
                "input ended before the document was closed",
                end,
                end,
            );
        }
        self.end_reported = true;
        match self.expect {
            Expect::AfterName { name } | Expect::SectionOpen { name, .. } => {
                self.expect = Expect::Node;
                raw_node(sink, name);
                return;
            }
            Expect::ResourceOpen { name } => {
                self.expect = Expect::Resource;
                raw_resource(sink, name);
                return;
            }
            Expect::Colon { name } => {
                sink.key(name.text(), name.start);
                self.missing_value(name.end, sink);
                return;
            }
            Expect::Value if self.stack.last() != Some(&Frame::List) => {
                self.missing_value(end, sink);
                return;
            }
            Expect::NodeTail => {
                self.expect = Expect::Node;
                self.stack.pop();
                sink.end_node(end);
                return;
            }
            _ => {}
        }
        match self.stack.last() {
            None => {
                self.expect = Expect::Nothing;
                sink.end_document();
            }
            Some(Frame::Node) => {
                self.stack.pop();
                self.expect = Expect::Node;
                sink.end_node(end);
            }
            Some(Frame::Resources { .. }) => {
                self.stack.pop();
                self.expect = Expect::Node;
                sink.end_resources(end);
            }
            Some(Frame::List) => {
                self.stack.pop();
                sink.end_list(end);
                self.after_value();
            }
            Some(_) => self.close_props(end, sink),
        }
    }

    /// Close the innermost construct made of properties.
    fn close_props<S: Sink>(&mut self, end: usize, sink: &mut S) {
        match self.stack.pop() {
            Some(Frame::Metadata) => {
                self.expect = Expect::Node;
                sink.end_metadata(end);
            }
            Some(Frame::Resource) => {
                self.expect = Expect::Resource;
                sink.end_resource(end);
            }
            Some(Frame::Map) => {
                sink.end_map(end);
                self.after_value();
            }
            _ => self.expect = Expect::NodeHead,
        }
    }

    fn after_value(&mut self) {
        self.expect = if self.stack.last() == Some(&Frame::List) {
            Expect::Value
        } else {
            Expect::Key
        };
    }

    fn missing_value<S: Sink>(&mut self, at: usize, sink: &mut S) {
        sink.problem(
            "native::missing-value",
            "property has no value; read as an empty string",
            at,
            at,
        );
        sink.string(Text::Static(""), at);
        self.expect = Expect::Key;
    }
}

fn scalar<S: Sink>(sink: &mut S, token: Token, buf: &[u8]) {
    let word = std::str::from_utf8(&buf[token.start..token.end]).unwrap_or_default();
    if let Ok(value) = word.parse() {
        sink.bool(value, token.end);
    } else if let Ok(value) = word.parse() {
        sink.int(value, token.end);
    } else if let Ok(value) = word.parse() {
        if word.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            problem(
                sink,
                token,
                "native::integer-range",
                "integer does not fit 64 bits; read as a float",
            );
        }
        sink.float(value, token.end);
    } else {
        problem(
            sink,
            token,
            "native::unquoted-string",
            "not a number or boolean; read as a string",
        );
        sink.string(token.text(), token.end);
    }
}

fn raw_node<S: Sink>(sink: &mut S, token: Token) {
    unexpected(sink, token);
    sink.start_node(Text::Static("raw_inline"), token.start);
    sink.key(Text::Static("format"), token.start);
    sink.string(Text::Static("native"), token.end);
    sink.key(Text::Static("content"), token.start);
    sink.string(token.source(), token.end);
    sink.end_node(token.end);
}

fn raw_resource<S: Sink>(sink: &mut S, token: Token) {
    sink.start_resource(token.start);
    raw_prop(sink, token);
    sink.end_resource(token.end);
}

fn raw_prop<S: Sink>(sink: &mut S, token: Token) {
    unexpected(sink, token);
    sink.key(Text::Static(""), token.start);
    sink.string(token.source(), token.end);
}

fn unexpected<S: Sink>(sink: &mut S, token: Token) {
    problem(
        sink,
        token,
        "native::unexpected-token",
        "unexpected token was kept as text",
    );
}

fn problem<S: Sink>(sink: &mut S, token: Token, code: &'static str, message: &'static str) {
    sink.problem(code, message, token.start, token.end);
}
