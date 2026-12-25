//! The parser: html5ever's tokenizer and tree builder, driven chunk by chunk,
//! reporting to a [`Backend`] as nodes are inserted.
//!
//! `parse()` uses a backend that builds a tree, `events()` and
//! `StreamingParser` one that produces events. Neither goes through the other.
//!
//! # What is kept
//!
//! A [`Handle`] owns the bookkeeping for its node, so a node's state lives
//! exactly as long as html5ever itself can refer to it: while it is on the
//! stack of open elements, in the list of active formatting elements, or the
//! head or form pointer. Nothing is recorded per finished node.
//!
//! # When an element has ended
//!
//! html5ever calls `TreeSink::pop` for only some of the elements it takes off
//! its stack; `pop_until` and the adoption agency truncate the stack without
//! a call. What does always happen is that the stack's handle is dropped, so
//! [`Handle`] counts its copies: an element with none left is off the stack,
//! and one that is also held by the formatting list or the form pointer is
//! off the stack when one copy is left. The two cases in which that other
//! holder lets go first are recognized in [`DomSink::still_open`].
//!
//! # Deep nesting
//!
//! For most block start tags html5ever looks for an open `p` from the
//! innermost open element outwards, which without a `p` goes all the way to
//! the root. Its loops cannot be changed from here, but they stop at the
//! names we give them. [`DomSink::hides`] ends such a search at the first
//! element from which nothing can be found; [`DomSink::shown_name`] lists
//! what that relies on.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use html5ever::buffer_queue::BufferQueue;
use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts};
use html5ever::{Attribute, ExpandedName, QualName, TokenizerResult, ns};

use crate::ast::{Diagnostic, Node, Severity, Span, is_void_element};
use crate::ids::NodeId;
use crate::markup::is_formatting;
use crate::source::{Located, Source};

/// Where a node goes: under `parent`, before `before` or last.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub parent: NodeId,
    pub before: Option<NodeId>,
}

/// Receives tree construction as it happens. Methods mirror the variants of
/// [`crate::Event`]; see there for their meaning.
pub(crate) trait Backend {
    /// Insert a doctype, comment, or element without its children.
    fn insert(&mut self, id: NodeId, at: Place, node: Node);
    fn text(&mut self, id: NodeId, at: Place, text: &str, span: Span);
    fn append_text(&mut self, id: NodeId, text: &str, span: Span);
    fn end(&mut self, id: NodeId, tag: &str, span: Span);
    fn reparent(&mut self, id: NodeId, at: Place);
    fn reparent_children(&mut self, from: NodeId, to: NodeId);
    fn detach(&mut self, id: NodeId);
    fn add_attrs(&mut self, id: NodeId, attrs: Vec<(String, String)>);
    fn diagnostic(&mut self, diagnostic: Diagnostic);
}

/// Code of the diagnostics that report content missing from the tree.
pub(crate) const DROPPED: &str = "html::dropped";

type Suspects = RefCell<Vec<Rc<NodeState>>>;

/// A sibling, and whether it is a text node that following text joins.
type Sibling = Option<(NodeId, bool)>;

struct NodeState {
    id: NodeId,
    /// `None` for the document and for comments.
    name: Option<QualName>,
    /// The node, until it is inserted.
    pending: RefCell<Option<Node>>,
    /// Attribute names, kept for `html` and `body` only: a second such tag
    /// adds the attributes that are missing.
    attr_names: RefCell<Vec<String>>,
    void: bool,
    /// An `annotation-xml` whose content is HTML.
    html_annotation: bool,

    parent: RefCell<Option<Rc<NodeState>>>,
    /// See [`DomSink::hides`]. True until the element is inserted.
    searches: Cell<Searches>,
    /// Child elements that have not ended.
    open_children: RefCell<Vec<Weak<NodeState>>>,
    /// It was given a child other than text.
    has_nodes: Cell<bool>,
    last_child: Cell<Sibling>,
    previous: Cell<Sibling>,

    /// Copies of the handle that html5ever holds.
    copies: Cell<usize>,
    /// The formatting list or the form pointer holds a copy too.
    held_elsewhere: Cell<bool>,
    queued: Cell<bool>,
    off_stack: Cell<bool>,
    ended: Cell<bool>,
    /// Created by the current token, so not yet with all of its holders.
    fresh: Cell<bool>,
    /// Token during which the element was created.
    created: usize,
    /// The token is this element's own start tag; otherwise it is implied.
    explicit: bool,

    start: Cell<usize>,
    end: Cell<usize>,
    /// Start of the first and end of the last child.
    content: Cell<Option<(usize, usize)>>,

    suspects: Weak<Suspects>,
}

/// What html5ever's searches of the open elements can find at an element or
/// further out. True where in doubt.
#[derive(Clone, Copy)]
struct Searches {
    /// A `p`, for a search that stops at the standard's "button scope".
    paragraph: bool,
    /// An `li`, `dd` or `dt`, for the search that their start tags make.
    item: bool,
}

impl Searches {
    const UNKNOWN: Searches = Searches {
        paragraph: true,
        item: true,
    };

    /// `outer` is the DOM parent's value. The next open element outwards is
    /// either that parent, or, for content moved out of a table, part of the
    /// table, where both searches stop and find nothing.
    ///
    /// The value stays right as the element stays open: what html5ever takes
    /// from between open elements is formatting elements and forms, which are
    /// on none of these lists, and it puts only formatting elements there.
    fn at(node: &NodeState, name: &QualName, outer: Searches) -> Searches {
        if node.is_integration_point() {
            return Searches {
                paragraph: false,
                item: false,
            };
        }
        if name.ns != ns!(html) {
            return outer;
        }
        let tag = &*name.local;
        Searches {
            paragraph: match tag {
                "p" => true,
                "applet" | "button" | "caption" | "html" | "marquee" | "object" | "table"
                | "td" | "template" | "th" => false,
                _ => outer.paragraph,
            },
            item: match tag {
                "li" | "dd" | "dt" => true,
                "article" | "aside" | "blockquote" | "body" | "center" | "details" | "dir"
                | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "header" | "hgroup"
                | "html" | "main" | "menu" | "nav" | "ol" | "section" | "summary" | "table"
                | "td" | "template" | "th" | "ul" => false,
                _ => outer.item,
            },
        }
    }
}

/// Containers whose names html5ever compares with nothing, while it handles
/// a tag from [`block_search`], apart from the two searches.
fn is_plain_container(name: &QualName) -> bool {
    name.ns == ns!(html)
        && matches!(
            &*name.local,
            "address"
                | "article"
                | "aside"
                | "blockquote"
                | "center"
                | "details"
                | "dialog"
                | "dir"
                | "div"
                | "dl"
                | "fieldset"
                | "figcaption"
                | "figure"
                | "footer"
                | "header"
                | "hgroup"
                | "main"
                | "menu"
                | "nav"
                | "ol"
                | "search"
                | "section"
                | "span"
                | "summary"
                | "ul"
        )
}

/// The searches that a token makes html5ever do.
#[derive(Clone, Copy, PartialEq)]
enum BlockSearch {
    /// Not known to be limited to the two below.
    Other,
    Paragraph,
    ItemAndParagraph,
}

fn block_search(token: &Token) -> BlockSearch {
    let Token::TagToken(Tag {
        kind: TagKind::StartTag,
        name,
        ..
    }) = token
    else {
        return BlockSearch::Other;
    };
    match &**name {
        "li" | "dd" | "dt" => BlockSearch::ItemAndParagraph,
        "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dialog"
        | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "h1" | "h2"
        | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "listing" | "main" | "menu"
        | "nav" | "ol" | "p" | "plaintext" | "pre" | "search" | "section" | "summary" | "table"
        | "ul" | "xmp" => BlockSearch::Paragraph,
        _ => BlockSearch::Other,
    }
}

impl NodeState {
    fn is(&self, tag: &str) -> bool {
        self.name
            .as_ref()
            .is_some_and(|n| n.ns == ns!(html) && &*n.local == tag)
    }

    /// Whether this is a MathML or SVG element with HTML content.
    fn is_integration_point(&self) -> bool {
        self.html_annotation
            || self.name.as_ref().is_some_and(|n| {
                let tag = &*n.local;
                (n.ns == ns!(mathml) && matches!(tag, "mi" | "mo" | "mn" | "ms" | "mtext"))
                    || (n.ns == ns!(svg) && matches!(tag, "foreignObject" | "desc" | "title"))
            })
    }

    fn cover(&self, span: Span) {
        self.content.set(Some(match self.content.get() {
            None => (span.start, span.end),
            Some((s, e)) => (s.min(span.start), e.max(span.end)),
        }));
    }
}

impl Drop for NodeState {
    /// Releases the chain of ancestors without recursion.
    fn drop(&mut self) {
        let mut next = self.parent.take();
        while let Some(node) = next {
            next = if Rc::strong_count(&node) == 1 {
                node.parent.take()
            } else {
                None
            };
        }
    }
}

/// html5ever's reference to a node.
pub(crate) struct Handle(Rc<NodeState>);

impl Handle {
    fn new(state: Rc<NodeState>) -> Self {
        state.copies.set(state.copies.get() + 1);
        Handle(state)
    }
}

impl Clone for Handle {
    fn clone(&self) -> Self {
        Handle::new(self.0.clone())
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let node = &self.0;
        let copies = node.copies.get() - 1;
        node.copies.set(copies);
        // This runs for every open element html5ever looks at, so it must not
        // queue those that are plainly still open.
        let suspect = copies == 0 || (copies == 1 && node.held_elsewhere.get());
        if suspect
            && !node.fresh.get()
            && node.name.is_some()
            && !node.queued.get()
            && !node.off_stack.get()
            && let Some(suspects) = node.suspects.upgrade()
        {
            node.queued.set(true);
            suspects.borrow_mut().push(node.clone());
        }
    }
}

/// Text of a character token, to find where the parts inserted from it are.
struct TokenText {
    text: StrTendril,
    span: Span,
    verbatim: bool,
    cursor: usize,
    /// Something other than white space was inserted.
    inserted: bool,
}

impl TokenText {
    /// White space between tags is dropped as the standard says and carries
    /// nothing, so it does not count.
    fn is_lost(&self) -> bool {
        !self.inserted && has_visible(&self.text)
    }

    fn claim(&mut self, part: &str) -> Option<Span> {
        let at = self.cursor + self.text[self.cursor..].find(part)?;
        self.cursor = at + part.len();
        self.inserted |= has_visible(part);
        Some(if self.verbatim {
            Span::new(self.span.start + at, self.span.start + self.cursor)
        } else {
            self.span
        })
    }
}

fn has_visible(text: &str) -> bool {
    text.bytes().any(|b| !b.is_ascii_whitespace())
}

enum TokenKind {
    Start(String),
    End(String),
    Text,
    Null,
    Doctype,
    Other,
}

struct CurrentToken {
    number: usize,
    kind: TokenKind,
    span: Span,
    text: Option<TokenText>,
    has_attrs: bool,
}

pub(crate) struct DomSink<B: Backend> {
    pub backend: RefCell<B>,
    next_id: Cell<u64>,
    document: Handle,
    token: RefCell<CurrentToken>,
    error_span: Cell<Span>,
    /// Character tokens that inserted nothing yet. In a table, html5ever
    /// collects text until the next tag before deciding where it goes.
    unclaimed: RefCell<std::collections::VecDeque<TokenText>>,
    /// Elements created by the current token.
    created: RefCell<Vec<Rc<NodeState>>>,
    /// Elements that lost a handle and may be off the stack.
    suspects: Rc<Suspects>,
    /// Elements off the stack whose end is not reported yet.
    closing: RefCell<Vec<Rc<NodeState>>>,
    /// Nodes are being moved; ends are reported once the token is done.
    moving: Cell<bool>,
    /// Off the stack, but `<title>` and the like after `</head>` still go
    /// into it until the body starts.
    head: RefCell<Option<Rc<NodeState>>>,
    /// End of `</html>` and `</body>`, which do not close their elements:
    /// later content is still added to them.
    html_end: Cell<Option<usize>>,
    body_end: Cell<Option<usize>>,
    /// The searches the current token makes.
    search: Cell<BlockSearch>,
    /// The current token's tag name is compared with the names of MathML
    /// elements.
    compares_mathml: Cell<bool>,
    /// The current token is represented in the tree.
    used: Cell<bool>,
    button: QualName,
    mtext: QualName,
}

impl<B: Backend> DomSink<B> {
    fn new(backend: B) -> Self {
        let suspects = Rc::<Suspects>::default();
        let document = Handle::new(Rc::new(NodeState {
            id: NodeId::DOCUMENT,
            name: None,
            pending: RefCell::default(),
            attr_names: RefCell::default(),
            void: false,
            html_annotation: false,
            parent: RefCell::default(),
            searches: Cell::new(Searches::UNKNOWN),
            open_children: RefCell::default(),
            has_nodes: Cell::new(false),
            last_child: Cell::default(),
            previous: Cell::default(),
            copies: Cell::new(0),
            held_elsewhere: Cell::new(false),
            queued: Cell::new(false),
            off_stack: Cell::new(false),
            ended: Cell::new(false),
            fresh: Cell::new(false),
            created: 0,
            explicit: false,
            start: Cell::new(0),
            end: Cell::new(0),
            content: Cell::default(),
            suspects: Weak::new(),
        }));
        DomSink {
            backend: RefCell::new(backend),
            next_id: Cell::new(1),
            document,
            token: RefCell::new(CurrentToken {
                number: 0,
                kind: TokenKind::Other,
                span: Span::NONE,
                text: None,
                has_attrs: false,
            }),
            error_span: Cell::new(Span::NONE),
            unclaimed: RefCell::default(),
            created: RefCell::default(),
            suspects,
            closing: RefCell::default(),
            moving: Cell::new(false),
            head: RefCell::default(),
            html_end: Cell::new(None),
            body_end: Cell::new(None),
            search: Cell::new(BlockSearch::Other),
            compares_mathml: Cell::new(false),
            used: Cell::new(false),
            button: QualName::new(None, ns!(html), "button".into()),
            mtext: QualName::new(None, ns!(mathml), "mtext".into()),
        }
    }

    /// The name html5ever is told an element has. It differs from the real one
    /// in three cases, none of which can change the tree except to correct it:
    ///
    /// 1. See [`Self::hides`].
    /// 2. The search that an `li`, `dd` or `dt` start tag makes should stop at
    ///    an integration point, but html5ever's list of "special" elements has
    ///    HTML names only. A `button` stops it.
    /// 3. `annotation-xml` with HTML content should stop searches like any
    ///    other integration point, but html5ever's `default_scope` leaves it
    ///    out. An `mtext` stops them and is otherwise treated the same.
    ///
    /// This was checked against html5ever 0.36.1. After an upgrade, look
    /// again at these parts of its tree builder:
    ///
    /// - `rules.rs`, "in body": what the start tags in [`block_search`] do. The
    ///   only names they compare with a plain container's are in
    ///   `close_p_element_in_button_scope` and the loop for `li`, `dd` and
    ///   `dt`. Tests of the current node are for headings, `option`,
    ///   `optgroup`, `template` and table parts.
    /// - `tag_sets.rs`: `button_scope` contains `button` and all names for
    ///   which [`Searches::at`] says no `p` is found; `special_tag` contains
    ///   `button` and all those for which it says no item is found.
    /// - `mod.rs`: `is_foreign` and
    ///   `adjusted_current_node_present_but_not_in_html_namespace` treat an
    ///   HTML element, and an integration point, the same way for start tags.
    ///   `appropriate_place_for_insertion`, `reset_insertion_mode`,
    ///   and the `table_scope` set do not name `button` or a plain
    ///   container.
    /// - `adoption_agency` and `remove_from_stack`: what can be taken from
    ///   between open elements, see [`Searches::at`].
    ///
    /// The test `hiding_changes_nothing` compares trees with and without the
    /// first case.
    fn shown_name<'a>(&'a self, node: &'a NodeState, name: &'a QualName) -> &'a QualName {
        if node.is_integration_point() {
            if self.search.get() == BlockSearch::ItemAndParagraph {
                &self.button
            } else if node.html_annotation && !self.compares_mathml.get() {
                &self.mtext
            } else {
                name
            }
        } else if self.hides(node, name) {
            &self.button
        } else {
            name
        }
    }

    /// Whether to show html5ever a `button` in place of this element.
    ///
    /// Both searches stop at a `button` and find nothing, which is what they
    /// would find if they went on past this element, only later. Nothing else
    /// that is done for these tokens depends on the name of a plain container.
    fn hides(&self, node: &NodeState, name: &QualName) -> bool {
        #[cfg(test)]
        if !tests::HIDE.get() {
            return false;
        }
        let found = node.searches.get();
        let nothing_found = match self.search.get() {
            BlockSearch::Other => false,
            BlockSearch::Paragraph => !found.paragraph,
            BlockSearch::ItemAndParagraph => !found.paragraph && !found.item,
        };
        nothing_found && is_plain_container(name)
    }

    fn begin_token(&self, token: &Token, located: Located) {
        self.search.set(block_search(token));
        self.compares_mathml.set(false);
        self.used.set(false);
        let Located { span, verbatim } = located;
        let mut text = None;
        let mut has_attrs = false;
        let kind = match token {
            Token::TagToken(Tag {
                kind, name, attrs, ..
            }) => {
                has_attrs = !attrs.is_empty();
                self.compares_mathml.set(matches!(
                    &**name,
                    "annotation-xml" | "mtext" | "mglyph" | "malignmark"
                ));
                let name = name.to_string();
                match kind {
                    TagKind::StartTag => TokenKind::Start(name),
                    TagKind::EndTag => TokenKind::End(name),
                }
            }
            Token::CharacterTokens(t) => {
                text = Some(TokenText {
                    text: t.clone(),
                    span,
                    verbatim,
                    cursor: 0,
                    inserted: false,
                });
                TokenKind::Text
            }
            Token::NullCharacterToken => TokenKind::Null,
            Token::DoctypeToken(_) => TokenKind::Doctype,
            _ => TokenKind::Other,
        };
        let mut current = self.token.borrow_mut();
        current.number += 1;
        current.kind = kind;
        current.span = span;
        current.text = text;
        current.has_attrs = has_attrs;
        self.error_span.set(span);
    }

    fn end_token(&self) {
        for node in self.created.take() {
            node.fresh.set(false);
            let copies = node.copies.get();
            node.held_elsewhere.set(copies > 1);
            // A form directly in a table is never put on the stack; the copy
            // left is the form pointer, which forms in templates don't get.
            if copies == 0 || (copies == 1 && node.is("form") && !in_template(&node)) {
                self.close(&node);
            }
        }
        self.moving.set(false);
        self.report_ends();
        // The tokenizer asks about the current node between tokens.
        self.search.set(BlockSearch::Other);

        let mut token = self.token.borrow_mut();
        let token = &mut *token;
        let end = token.span.end;
        match &token.kind {
            TokenKind::Text => {
                if let Some(text) = token.text.take() {
                    if text.cursor == 0 {
                        self.unclaimed.borrow_mut().push_back(text);
                    } else if text.is_lost() {
                        self.report_dropped(text.span, "Text dropped: not allowed here".into());
                    }
                }
            }
            // Does not end the run of text that html5ever collects in a table.
            TokenKind::Null => {
                if !self.used.get() {
                    self.report_dropped(token.span, "NUL character dropped".into());
                }
            }
            kind => {
                for text in self.unclaimed.take() {
                    if text.is_lost() {
                        self.report_dropped(text.span, "Text dropped: not allowed here".into());
                    }
                }
                match kind {
                    // Without attributes, these say nothing the tree does not.
                    TokenKind::Start(name)
                        if !self.used.get()
                            && (token.has_attrs
                                || !matches!(name.as_str(), "html" | "head" | "body")) =>
                    {
                        let message = format!("<{name}> tag dropped: not allowed here");
                        self.report_dropped(token.span, message);
                    }
                    TokenKind::Doctype if !self.used.get() => {
                        self.report_dropped(token.span, "Misplaced doctype dropped".into());
                    }
                    TokenKind::End(name) if name == "body" => self.body_end.set(Some(end)),
                    TokenKind::End(name) if name == "html" => self.html_end.set(Some(end)),
                    _ => {}
                }
            }
        }
    }

    fn report_dropped(&self, span: Span, message: String) {
        self.backend.borrow_mut().diagnostic(Diagnostic {
            span,
            severity: Severity::Warning,
            message,
            code: DROPPED,
        });
    }

    /// The source range of text that is being inserted.
    fn claim_text(&self, part: &str) -> Span {
        let mut token = self.token.borrow_mut();
        if let Some(text) = &mut token.text {
            return text.claim(part).unwrap_or(text.span);
        }
        if let TokenKind::Null = token.kind {
            self.used.set(true);
            return token.span;
        }
        let mut unclaimed = self.unclaimed.borrow_mut();
        while let Some(front) = unclaimed.front_mut() {
            if let Some(span) = front.claim(part) {
                return span;
            }
            unclaimed.pop_front();
        }
        token.span
    }

    /// Whether an element that just lost a handle is still on the stack.
    fn still_open(&self, node: &NodeState) -> bool {
        match node.copies.get() {
            0 => false,
            1 if node.held_elsewhere.get() => {
                // A fourth identical formatting element pushes the first out
                // of the formatting list, and `</form>` always clears the
                // form pointer. In both cases the copy left is the stack's.
                let released = match &self.token.borrow().kind {
                    TokenKind::Start(tag) => is_formatting(tag) && node.is(tag),
                    TokenKind::End(tag) => tag == "form" && node.is("form"),
                    _ => false,
                };
                if released {
                    node.held_elsewhere.set(false);
                }
                released
            }
            _ => true,
        }
    }

    /// Note that `node` is off the stack, at the current token.
    fn close(&self, node: &Rc<NodeState>) {
        if !node.off_stack.replace(true) {
            self.set_end(node);
            self.closing.borrow_mut().push(node.clone());
        }
    }

    fn set_end(&self, node: &NodeState) {
        let token = self.token.borrow();
        let own_tag = match &token.kind {
            TokenKind::End(tag) => node.name.as_ref().is_some_and(|n| {
                (*n.local).eq_ignore_ascii_case(tag) || (is_heading(&n.local) && is_heading(tag))
            }),
            TokenKind::Start(_) => node.explicit && node.created == token.number,
            _ => false,
        };
        let mut end = if own_tag {
            token.span.end
        } else {
            token.span.start
        };
        if node.is("html") {
            end = self.html_end.get().unwrap_or(end);
        } else if node.is("body") {
            end = self.body_end.get().or(self.html_end.get()).unwrap_or(end);
        }
        node.end.set(end);
    }

    /// Report the end of elements that are off the stack, innermost first.
    /// One that still contains an open element ends after it.
    fn report_ends(&self) {
        for node in self.suspects.take() {
            node.queued.set(false);
            if !node.fresh.get()
                && !node.off_stack.get()
                && !node.is("head")
                && !self.still_open(&node)
            {
                self.close(&node);
            }
        }
        for node in self.closing.take() {
            let mut next = Some(node);
            while let Some(node) = next.take() {
                if !node.off_stack.get()
                    || node.ended.get()
                    || !node.open_children.borrow().is_empty()
                {
                    break;
                }
                node.ended.set(true);
                let mut span = Span::new(node.start.get(), node.end.get().max(node.start.get()));
                if let Some((s, e)) = node.content.get() {
                    span.start = span.start.min(s);
                    span.end = span.end.max(e);
                }
                if !node.void
                    && node.pending.borrow().is_none()
                    && let Some(name) = &node.name
                {
                    self.backend.borrow_mut().end(node.id, &name.local, span);
                }
                let parent = node.parent.take();
                if let Some(parent) = &parent {
                    forget_child(parent, &node);
                    parent.cover(span);
                }
                next = parent;
            }
        }
    }

    fn close_head(&self) {
        if let Some(head) = self.head.take() {
            head.off_stack.set(true);
            self.closing.borrow_mut().push(head);
        }
    }

    fn insert_child(&self, parent: &Rc<NodeState>, before: Option<&Rc<NodeState>>, child: Child) {
        if let Child::Node(node) = &child
            && (node.is("body") || node.is("frameset"))
        {
            self.close_head();
        }
        if !self.moving.get() {
            self.report_ends();
        }
        let at = Place {
            parent: parent.id,
            before: before.map(|b| b.id),
        };
        let previous = match before {
            Some(b) => b.previous.get(),
            None => parent.last_child.get(),
        };
        let inserted = match child {
            Child::Text(text) => {
                if text.is_empty() {
                    return;
                }
                let span = self.claim_text(&text);
                parent.cover(span);
                if let Some((id, true)) = previous {
                    self.backend.borrow_mut().append_text(id, &text, span);
                    return;
                }
                let id = self.allocate();
                self.backend.borrow_mut().text(id, at, &text, span);
                (id, true)
            }
            Child::Node(node) => {
                parent.has_nodes.set(true);
                let start = node.start.get();
                match node.pending.take() {
                    Some(mut pending) => {
                        if let Some(name) = &node.name {
                            let searches = Searches::at(&node, name, parent.searches.get());
                            node.searches.set(searches);
                        }
                        if let Some((s, _)) = node.content.get() {
                            node.start.set(start.min(s));
                            if let Node::Element { span, .. } = &mut pending {
                                *span = Span::new(node.start.get(), node.start.get());
                            }
                        }
                        self.backend.borrow_mut().insert(node.id, at, pending);
                    }
                    None => self.backend.borrow_mut().reparent(node.id, at),
                }
                let end = node.end.get().max(node.start.get());
                parent.cover(Span::new(node.start.get(), end));
                node.previous.set(previous);
                if node.name.is_some() && !node.ended.get() {
                    parent.open_children.borrow_mut().push(Rc::downgrade(&node));
                    node.parent.replace(Some(parent.clone()));
                }
                (node.id, false)
            }
        };
        match before {
            Some(b) => b.previous.set(Some(inserted)),
            None => parent.last_child.set(Some(inserted)),
        }
    }

    fn allocate(&self) -> NodeId {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        NodeId(id)
    }

    fn create(&self, name: Option<QualName>, node: Node, html_annotation: bool) -> Handle {
        let token = self.token.borrow();
        let explicit = match (&token.kind, &name) {
            (TokenKind::Start(tag), Some(name)) => {
                (*name.local).eq_ignore_ascii_case(tag) || (tag == "image" && &*name.local == "img")
            }
            (_, Some(_)) => false,
            (_, None) => true,
        };
        if explicit {
            self.used.set(true);
        }
        let mut node = node;
        let span = if explicit {
            token.span
        } else {
            Span::new(token.span.start, token.span.start)
        };
        let mut void = false;
        let mut attr_names = Vec::new();
        match &mut node {
            Node::Element {
                span: s,
                self_closing,
                attrs,
                tag,
                ..
            } => {
                *s = span;
                void = *self_closing;
                if tag == "html" || tag == "body" {
                    attr_names = attrs.iter().map(|(n, _)| n.clone()).collect();
                }
            }
            Node::Doctype { span: s, .. }
            | Node::Text { span: s, .. }
            | Node::Comment { span: s, .. }
            | Node::Raw { span: s, .. } => *s = span,
        }
        let is_element = name.is_some();
        let state = Rc::new(NodeState {
            id: self.allocate(),
            name,
            pending: RefCell::new(Some(node)),
            attr_names: RefCell::new(attr_names),
            void,
            html_annotation,
            parent: RefCell::default(),
            searches: Cell::new(Searches::UNKNOWN),
            open_children: RefCell::default(),
            has_nodes: Cell::new(false),
            last_child: Cell::default(),
            previous: Cell::default(),
            copies: Cell::new(0),
            held_elsewhere: Cell::new(false),
            queued: Cell::new(false),
            off_stack: Cell::new(false),
            ended: Cell::new(false),
            fresh: Cell::new(true),
            created: token.number,
            explicit,
            start: Cell::new(span.start),
            end: Cell::new(span.end),
            content: Cell::default(),
            suspects: Rc::downgrade(&self.suspects),
        });
        if is_element {
            self.created.borrow_mut().push(state.clone());
        }
        Handle::new(state)
    }

    fn insert_handle(
        &self,
        parent: &Rc<NodeState>,
        before: Option<&Rc<NodeState>>,
        child: NodeOrText<Handle>,
    ) {
        let child = match child {
            NodeOrText::AppendNode(node) => Child::Node(node.0.clone()),
            NodeOrText::AppendText(text) => Child::Text(text),
        };
        self.insert_child(parent, before, child);
    }
}

enum Child {
    Text(StrTendril),
    Node(Rc<NodeState>),
}

fn forget_child(parent: &NodeState, child: &Rc<NodeState>) {
    let mut open = parent.open_children.borrow_mut();
    if let Some(i) = open
        .iter()
        .rposition(|c| std::ptr::eq(c.as_ptr(), Rc::as_ptr(child)))
    {
        open.remove(i);
    }
}

fn in_template(node: &NodeState) -> bool {
    let mut next = node.parent.borrow().clone();
    while let Some(node) = next {
        if node.is("template") {
            return true;
        }
        next = node.parent.borrow().clone();
    }
    false
}

fn is_heading(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

/// Attribute name as written: html5ever splits `xlink:href` and the like on
/// foreign elements into prefix and local name.
fn attributes(attrs: Vec<Attribute>) -> Vec<(String, String)> {
    attrs
        .into_iter()
        .map(|a| {
            let name = match &a.name.prefix {
                Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", a.name.local),
                _ => a.name.local.to_string(),
            };
            (name, a.value.to_string())
        })
        .collect()
}

impl<B: Backend> TreeSink for DomSink<B> {
    type Handle = Handle;
    type Output = ();
    type ElemName<'a>
        = ExpandedName<'a>
    where
        Self: 'a;

    fn finish(self) {}

    fn parse_error(&self, message: Cow<'static, str>) {
        self.backend.borrow_mut().diagnostic(Diagnostic {
            span: self.error_span.get(),
            severity: Severity::Warning,
            message: message.into_owned(),
            code: "html::parse-error",
        });
    }

    fn get_document(&self) -> Handle {
        self.document.clone()
    }

    fn elem_name<'a>(&'a self, target: &'a Handle) -> ExpandedName<'a> {
        let name = target
            .0
            .name
            .as_ref()
            .expect("html5ever asks for names of elements only");
        self.shown_name(&target.0, name).expanded()
    }

    fn is_mathml_annotation_xml_integration_point(&self, target: &Handle) -> bool {
        target.0.html_annotation
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Handle {
        let node = Node::Element {
            tag: name.local.to_string(),
            attrs: attributes(attrs),
            children: Vec::new(),
            self_closing: name.ns == ns!(html) && is_void_element(&name.local),
            span: Span::NONE,
        };
        self.create(
            Some(name),
            node,
            flags.mathml_annotation_xml_integration_point,
        )
    }

    fn create_comment(&self, text: StrTendril) -> Handle {
        let node = Node::Comment {
            content: text.to_string(),
            span: Span::NONE,
        };
        self.create(None, node, false)
    }

    /// HTML has no processing instructions: `<?` starts a comment.
    fn create_pi(&self, target: StrTendril, data: StrTendril) -> Handle {
        let node = Node::Comment {
            content: format!("?{target} {data}"),
            span: Span::NONE,
        };
        self.create(None, node, false)
    }

    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        self.insert_handle(&parent.0, None, child);
    }

    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        prev_element: &Handle,
        child: NodeOrText<Handle>,
    ) {
        let parent = element.0.parent.borrow().clone();
        match parent {
            Some(parent) => self.insert_handle(&parent, Some(&element.0), child),
            None => self.insert_handle(&prev_element.0, None, child),
        }
    }

    fn append_before_sibling(&self, sibling: &Handle, child: NodeOrText<Handle>) {
        let parent = sibling.0.parent.borrow().clone();
        if let Some(parent) = parent {
            self.insert_handle(&parent, Some(&sibling.0), child);
        }
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        let node = Node::Doctype {
            name: name.to_string(),
            public_id: public_id.to_string(),
            system_id: system_id.to_string(),
            span: Span::NONE,
        };
        let doctype = self.create(None, node, false);
        self.insert_child(&self.document.0, None, Child::Node(doctype.0.clone()));
    }

    fn pop(&self, node: &Handle) {
        if node.0.is("head") {
            self.set_end(&node.0);
            *self.head.borrow_mut() = Some(node.0.clone());
        } else {
            self.close(&node.0);
        }
    }

    /// Template contents are the template's children in our tree.
    fn get_template_contents(&self, target: &Handle) -> Handle {
        target.clone()
    }

    /// Keeps `<template shadowrootmode>` an ordinary element.
    fn allow_declarative_shadow_roots(&self, _: &Handle) -> bool {
        false
    }

    fn same_node(&self, x: &Handle, y: &Handle) -> bool {
        Rc::ptr_eq(&x.0, &y.0)
    }

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn add_attrs_if_missing(&self, target: &Handle, attrs: Vec<Attribute>) {
        let mut names = target.0.attr_names.borrow_mut();
        self.used.set(true);
        let mut missing = attributes(attrs);
        missing.retain(|(name, _)| {
            let present = names.contains(name);
            if present {
                let message = format!("{name} dropped: a repeated tag cannot replace attributes");
                self.report_dropped(self.error_span.get(), message);
            }
            !present
        });
        if missing.is_empty() {
            return;
        }
        names.extend(missing.iter().map(|(name, _)| name.clone()));
        self.backend.borrow_mut().add_attrs(target.0.id, missing);
    }

    fn remove_from_parent(&self, target: &Handle) {
        self.moving.set(true);
        let node = &target.0;
        // Only without a `<body>` tag, so the body has no attributes.
        if node.is("body") && node.has_nodes.get() {
            let start = node.start.get();
            let start = node.content.get().map_or(start, |(s, _)| s.min(start));
            let span = Span::new(start, self.token.borrow().span.start);
            self.report_dropped(span, "Body dropped: a <frameset> replaces it".into());
        }
        // The adoption agency calls this for elements it has just created too.
        let Some(parent) = node.parent.take() else {
            return;
        };
        forget_child(&parent, node);
        if parent.last_child.get().is_some_and(|(id, _)| id == node.id) {
            parent.last_child.set(node.previous.get());
        }
        if parent.off_stack.get() {
            self.closing.borrow_mut().push(parent);
        }
        self.backend.borrow_mut().detach(node.id);
    }

    fn reparent_children(&self, node: &Handle, new_parent: &Handle) {
        self.moving.set(true);
        let (from, to) = (&node.0, &new_parent.0);
        for child in from.open_children.take() {
            if let Some(child) = child.upgrade() {
                child.parent.replace(Some(to.clone()));
                to.open_children.borrow_mut().push(Rc::downgrade(&child));
            }
        }
        to.last_child.set(from.last_child.take());
        to.content.set(from.content.get());
        self.backend.borrow_mut().reparent_children(from.id, to.id);
    }
}

/// Passes tokens on to the tree builder along with their source ranges.
struct Locator<B: Backend> {
    builder: TreeBuilder<Handle, DomSink<B>>,
    source: Rc<RefCell<Source>>,
    queue: Rc<BufferQueue>,
}

impl<B: Backend> TokenSink for Locator<B> {
    type Handle = Handle;

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<Handle> {
        let sink = &self.builder.sink;
        if let Token::ParseError(message) = &token {
            let span = self.source.borrow().error_span(&self.queue);
            let dropped = match &**message {
                "Duplicate attribute" => Some("Duplicate attribute dropped"),
                "Attributes on an end tag" => Some("Attributes of an end tag dropped"),
                _ => None,
            };
            if let Some(message) = dropped {
                sink.report_dropped(span, message.into());
                return TokenSinkResult::Continue;
            }
            sink.error_span.set(span);
            return self.builder.process_token(token, line);
        }
        if let Token::EOFToken = token
            && let Some(span) = self.source.borrow_mut().unfinished()
        {
            sink.report_dropped(span, "Dropped: the input ends inside this tag".into());
        }
        let located = self.source.borrow_mut().locate(&token, &self.queue);
        sink.begin_token(&token, located);
        let result = self.builder.process_token(token, line);
        sink.end_token();
        result
    }

    fn end(&self) {
        self.builder.sink.close_head();
        self.builder.end();
        self.builder.sink.report_ends();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.builder
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

/// The incremental parser behind every reader API.
pub(crate) struct Driver<B: Backend> {
    tokenizer: Tokenizer<Locator<B>>,
    source: Rc<RefCell<Source>>,
    queue: Rc<BufferQueue>,
}

impl<B: Backend> Driver<B> {
    pub fn new(backend: B) -> Self {
        let source = Rc::new(RefCell::new(Source::new()));
        let queue = Rc::new(BufferQueue::default());
        let builder = TreeBuilder::new(
            DomSink::new(backend),
            TreeBuilderOpts {
                // Nothing here runs scripts, so `<noscript>` has content.
                scripting_enabled: false,
                ..Default::default()
            },
        );
        let locator = Locator {
            builder,
            source: source.clone(),
            queue: queue.clone(),
        };
        let tokenizer = Tokenizer::new(
            locator,
            TokenizerOpts {
                // html5ever would drop U+FEFF at the start of every chunk.
                discard_bom: false,
                ..Default::default()
            },
        );
        Driver {
            tokenizer,
            source,
            queue,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        self.advance(chunk, false);
    }

    fn advance(&mut self, chunk: &[u8], last: bool) {
        let (text, replaced) = self.source.borrow_mut().decode(chunk, last);
        if replaced {
            let sink = &self.tokenizer.sink.builder.sink;
            sink.error_span
                .set(self.source.borrow().error_span(&self.queue));
            sink.parse_error(Cow::Borrowed("Invalid UTF-8 replaced with U+FFFD"));
        }
        self.queue.push_back(text);
        while let TokenizerResult::Script(_) = self.tokenizer.feed(&self.queue) {}
        self.source.borrow_mut().compact();
    }

    pub fn backend(&self) -> std::cell::RefMut<'_, B> {
        self.tokenizer.sink.builder.sink.backend.borrow_mut()
    }

    pub fn finish(mut self) -> B {
        self.advance(&[], true);
        self.tokenizer.end();
        self.tokenizer.sink.builder.sink.backend.into_inner()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use crate::{HtmlDoc, Parse};

    thread_local! {
        /// Whether [`super::DomSink::hides`] is in effect.
        pub(super) static HIDE: Cell<bool> = const { Cell::new(true) };
    }

    #[test]
    fn hiding_changes_nothing() {
        const TAGS: &[&str] = &[
            "p",
            "div",
            "ul",
            "li",
            "dl",
            "dd",
            "dt",
            "span",
            "b",
            "a",
            "i",
            "button",
            "table",
            "tr",
            "td",
            "caption",
            "h1",
            "h2",
            "form",
            "section",
            "object",
            "template",
            "select",
            "option",
            "svg",
            "foreignObject",
            "math",
            "mi",
            "hr",
            "pre",
            "fieldset",
            "nobr",
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as usize % below
        };
        for _ in 0..4000 {
            let mut input = String::from("<!DOCTYPE html>");
            for i in 0..30 {
                let tag = TAGS[random(TAGS.len())];
                match random(5) {
                    0 => input.push_str(&i.to_string()),
                    1 => input.push_str(&format!("</{tag}>")),
                    _ => input.push_str(&format!("<{tag}>")),
                }
            }
            let (hidden, _) = HtmlDoc::parse(input.as_bytes());
            HIDE.set(false);
            let (plain, _) = HtmlDoc::parse(input.as_bytes());
            HIDE.set(true);
            assert_eq!(hidden, plain, "{input}");
        }
    }
}
