//! Streaming Fountain writer: events → text.
//!
//! What a line means in Fountain can depend on the line after it: capitals are
//! a character cue above dialogue and action above an empty line. So the writer
//! holds the first line of an unforced block until it knows what follows, and
//! adds the forcing prefix if the line would otherwise be read as something
//! else. Later lines of action and dialogue, and other blocks, are written to
//! the sink as they end.
//!
//! ```no_run
//! use fountain_fmt::{OwnedEvent, Writer};
//!
//! let mut w = Writer::new(Vec::<u8>::new());
//! w.write_event(OwnedEvent::StartSceneHeading { forced: false });
//! w.write_event(OwnedEvent::Text("INT. OFFICE - DAY".into()));
//! w.write_event(OwnedEvent::EndSceneHeading { number: None });
//! let bytes = w.finish();
//! ```

use std::io::Write;

use crate::events::{DialogueGroup, DialogueRole, Event};
use crate::scan::{self, Line, Marker, TitleStart};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Scene,
    Action,
    Character,
    Dialogue,
    Parenthetical,
    Transition,
    Centered,
    Lyric,
    Synopsis,
    Section,
    PageBreak,
    Note,
    Boneyard,
    /// A boneyard that the next block follows on the same line.
    BoneyardPrefix,
}

impl Kind {
    /// See [`Marker::separates`].
    fn separates(self) -> bool {
        matches!(
            self,
            Kind::Synopsis
                | Kind::Section
                | Kind::PageBreak
                | Kind::Note
                | Kind::Boneyard
                | Kind::BoneyardPrefix
        )
    }

    fn dialogue_role(self) -> DialogueRole {
        match self {
            Kind::Character => DialogueRole::Cue,
            Kind::Dialogue | Kind::Parenthetical => DialogueRole::Speech,
            Kind::Lyric | Kind::BoneyardPrefix => DialogueRole::Either,
            _ => DialogueRole::Outside,
        }
    }
}

/// An unforced block whose forcing prefix depends on what follows its first
/// line.
struct Held {
    kind: Kind,
    /// Offset of the block in `out`.
    start: usize,
    /// Offset of the end of its first line in `out`.
    first_line_end: usize,
    has_more_lines: bool,
    separated: bool,
    /// Where the lines start that may yet turn out to be a title page, if this
    /// block starts the document.
    title_from: Option<usize>,
}

/// The block being written.
struct Frame {
    kind: Kind,
    forced: bool,
    dual: bool,
    /// Offset of the content in `out`.
    start: usize,
    /// Offset in `out` of the content after the closer, which is written when
    /// the block ends.
    trailing: Option<usize>,
}

/// Streaming Fountain writer. Feed it events with
/// [`write_event`](Writer::write_event), then call [`finish`](Writer::finish).
///
/// Errors from the sink are ignored; wrap the sink to observe them.
pub struct Writer<W: Write> {
    sink: W,
    /// Output not yet passed to the sink.
    out: String,
    frame: Option<Frame>,
    held: Option<Held>,
    previous: Option<(Kind, bool)>,
    after_title: bool,
    group: DialogueGroup,
    /// Whether an empty line, or equivalent, precedes the current block.
    separated: bool,
    blank_lines: usize,
    /// Nothing but whitespace and boneyards on the current line so far.
    at_line_start: bool,
    line_is_empty: bool,
}

impl<W: Write> Writer<W> {
    pub fn new(sink: W) -> Self {
        Self::with_capacity(sink, 4096)
    }

    /// Like [`Writer::new`], but reserves `out_capacity` bytes up front.
    pub fn with_capacity(sink: W, out_capacity: usize) -> Self {
        Writer {
            sink,
            out: String::with_capacity(out_capacity),
            frame: None,
            held: None,
            previous: None,
            after_title: false,
            group: DialogueGroup::default(),
            separated: true,
            blank_lines: 0,
            at_line_start: true,
            line_is_empty: true,
        }
    }

    pub fn write_event(&mut self, event: Event<'_>) {
        match event {
            Event::StartDocument | Event::StartDialogueBlock | Event::EndDialogueBlock => {}
            Event::EndDocument => self.end_document(),
            Event::Metadata { key, value } => self.title_field(&key, &value),
            Event::BlankLines { count } => self.blank_lines += count,

            Event::StartSceneHeading { forced } => {
                self.start(Kind::Scene, forced);
                self.prefix(if forced { "." } else { "" });
            }
            Event::StartAction { forced } => {
                self.start(Kind::Action, forced);
                self.prefix(if forced { "!" } else { "" });
            }
            Event::StartCharacter { forced, dual } => {
                self.start(Kind::Character, forced);
                self.prefix(if forced { "@" } else { "" });
                if let Some(frame) = &mut self.frame {
                    frame.dual = dual;
                }
            }
            Event::StartDialogue => self.start(Kind::Dialogue, false),
            Event::StartParenthetical => self.start(Kind::Parenthetical, false),
            Event::StartTransition { forced } => {
                self.start(Kind::Transition, forced);
                self.prefix(if forced { "> " } else { "" });
            }
            Event::StartCentered => {
                self.start(Kind::Centered, true);
                self.prefix("> ");
            }
            Event::StartLyric => {
                self.start(Kind::Lyric, true);
                self.prefix("~");
            }
            Event::StartSynopsis => {
                self.start(Kind::Synopsis, true);
                self.prefix("= ");
            }
            Event::StartSection { level } => {
                self.start(Kind::Section, true);
                for _ in 0..level.max(1) {
                    self.out.push('#');
                }
                self.prefix(" ");
            }
            Event::PageBreak { equals } => {
                self.start(Kind::PageBreak, true);
                for _ in 0..equals.max(3) {
                    self.out.push('=');
                }
                self.end(None);
            }
            Event::NoteBlock(text) => {
                self.start(Kind::Note, true);
                self.note(&text);
                self.end(None);
            }
            Event::BoneyardBlock { text, same_line } => {
                let kind = if same_line {
                    Kind::BoneyardPrefix
                } else {
                    Kind::Boneyard
                };
                self.start(kind, true);
                self.boneyard(&text);
                self.end(None);
            }

            Event::EndSceneHeading { number } => self.end(number.as_deref()),
            Event::EndAction
            | Event::EndCharacter
            | Event::EndDialogue
            | Event::EndParenthetical
            | Event::EndTransition
            | Event::EndCentered
            | Event::EndLyric
            | Event::EndSynopsis
            | Event::EndSection => self.end(None),

            // Inline content outside a block has no place in the output.
            _ if self.frame.is_none() => {}
            Event::Text(text) => self.text(&text),
            Event::StartBold | Event::EndBold => self.delimiter("**"),
            Event::StartItalic | Event::EndItalic => self.delimiter("*"),
            Event::StartUnderline | Event::EndUnderline => self.delimiter("_"),
            Event::Note(text) => self.note(&text),
            Event::Boneyard(text) => self.boneyard(&text),
            Event::LineBreak => self.line_break(),
            Event::Trailing => {
                if let Some(frame) = &mut self.frame {
                    frame.trailing.get_or_insert(self.out.len());
                }
            }
        }
    }

    /// Write whatever is left and return the sink.
    pub fn finish(mut self) -> W {
        self.end_document();
        self.sink
    }

    fn end_document(&mut self) {
        self.end(None);
        self.resolve_held(true, false);
        if matches!(self.previous, Some((Kind::BoneyardPrefix, _))) {
            self.out.push('\n');
            self.previous = Some((Kind::Boneyard, true));
        }
        for _ in 0..std::mem::take(&mut self.blank_lines) {
            self.out.push('\n');
        }
        self.flush();
    }

    fn flush(&mut self) {
        let _ = self.sink.write_all(self.out.as_bytes());
        self.out.clear();
    }

    fn title_field(&mut self, key: &str, value: &str) {
        let blank_lines = std::mem::take(&mut self.blank_lines);
        // An empty line between fields would end the title page.
        if !self.after_title {
            for _ in 0..blank_lines {
                self.out.push('\n');
            }
        }
        self.out.push_str(key);
        self.out.push(':');
        for (i, line) in value.split('\n').enumerate() {
            let line = scan::trim(line);
            if line.is_empty() {
                continue;
            }
            self.out.push_str(if i == 0 { " " } else { "\n    " });
            self.out.push_str(line);
        }
        self.out.push('\n');
        self.after_title = true;
        self.flush();
    }

    /// Position the output for a new block.
    fn start(&mut self, kind: Kind, forced: bool) {
        self.end(None);
        let mut blank_lines = std::mem::take(&mut self.blank_lines);
        let is_speech = matches!(kind, Kind::Dialogue | Kind::Parenthetical);
        if is_speech && self.group.is_open() {
            blank_lines = 0;
        }
        let after_prefix = matches!(self.previous, Some((Kind::BoneyardPrefix, _)));
        if self.needs_blank_line(kind, forced) {
            blank_lines = blank_lines.max(1);
        }
        self.group.place(kind.dialogue_role(), blank_lines);
        // A boneyard says nothing about the block after it on its line.
        if kind != Kind::BoneyardPrefix || blank_lines > 0 {
            let speech = blank_lines == 0 && (is_speech || kind == Kind::Lyric);
            self.resolve_held(blank_lines > 0 || kind.separates(), speech);
        }
        if self.held.is_none() {
            self.flush();
        }

        if after_prefix && blank_lines > 0 {
            self.out.push('\n');
        }
        if !after_prefix || blank_lines > 0 {
            self.separated = blank_lines > 0
                || self
                    .previous
                    .is_none_or(|(previous, _)| previous.separates());
        }
        for _ in 0..blank_lines {
            self.out.push('\n');
        }
        let starts_document = self.previous.is_none() && !self.after_title;
        self.at_line_start = true;
        self.line_is_empty = true;
        let start = self.out.len();
        self.frame = Some(Frame {
            kind,
            forced,
            dual: false,
            start,
            trailing: None,
        });
        if !forced
            && matches!(
                kind,
                Kind::Scene | Kind::Action | Kind::Character | Kind::Transition
            )
        {
            self.held = Some(Held {
                kind,
                start,
                first_line_end: start,
                has_more_lines: false,
                separated: self.separated,
                title_from: starts_document.then_some(start),
            });
        }
    }

    /// Whether `kind` directly below the previous block would change how either
    /// is read. Never the case for blocks as the parser produced them.
    fn needs_blank_line(&self, kind: Kind, forced: bool) -> bool {
        let Some((previous, previous_forced)) = self.previous else {
            return self.after_title;
        };
        if previous == Kind::BoneyardPrefix {
            return false;
        }
        let joins_text = self.group.is_open()
            || matches!(
                previous,
                Kind::Action | Kind::Dialogue | Kind::Parenthetical
            );
        let previous_needs_it = !previous_forced
            && matches!(previous, Kind::Scene | Kind::Transition)
            && !kind.separates();
        previous_needs_it
            || match kind {
                Kind::Scene | Kind::Transition | Kind::Character if !forced => {
                    !previous.separates()
                }
                Kind::Action if !forced => joins_text,
                Kind::Note => joins_text,
                _ => false,
            }
    }

    fn prefix(&mut self, prefix: &str) {
        self.out.push_str(prefix);
        if let Some(frame) = &mut self.frame {
            frame.start = self.out.len();
        }
        self.at_line_start = prefix.is_empty();
        self.line_is_empty = prefix.is_empty();
    }

    /// Finish the current block, if there is one.
    fn end(&mut self, scene_number: Option<&str>) {
        let Some(frame) = self.frame.take() else {
            return;
        };
        let closer_at = frame.trailing.unwrap_or(self.out.len());
        let mut forced = frame.forced;
        match frame.kind {
            Kind::Scene => {
                if let Some(number) = scene_number {
                    self.out.insert_str(closer_at, &format!(" #{number}#"));
                }
                if !forced && scan::scene_prefix(&self.out[frame.start..]).is_none() {
                    self.out.insert(frame.start, '.');
                    forced = true;
                }
            }
            Kind::Transition if !forced => {
                let text = &self.out[frame.start..];
                if !Line::of(text).is_transition(text, 0) || scan::scene_prefix(text).is_some() {
                    self.out.insert_str(frame.start, "> ");
                    forced = true;
                }
            }
            Kind::Character => {
                if frame.dual {
                    self.out.insert_str(closer_at, " ^");
                }
                let text = &self.out[frame.start..];
                if !forced && !self.reads_as_character(text) {
                    self.out.insert(frame.start, '@');
                    forced = true;
                }
            }
            // Two spaces keep an empty line part of the dialogue.
            Kind::Dialogue if self.line_is_empty => self.out.push_str("  "),
            Kind::Centered => self.out.insert_str(closer_at, " <"),
            Kind::Action => self.check_title(),
            _ => {}
        }
        if frame.kind != Kind::BoneyardPrefix {
            if forced {
                self.held = None;
            } else if let Some(held) = &mut self.held
                && !held.has_more_lines
            {
                held.first_line_end = self.out.len();
            }
            self.out.push('\n');
        }
        self.previous = Some((frame.kind, forced));
        if self.held.is_none() {
            self.flush();
        }
    }

    /// Whether `text`, written without a prefix, is a character cue if dialogue
    /// follows.
    fn reads_as_character(&self, text: &str) -> bool {
        let line = Line::of(text);
        let starts_document = self
            .held
            .as_ref()
            .is_some_and(|held| held.title_from.is_some());
        !text.is_empty()
            && line.is_character(text, 0)
            && scan::scene_prefix(text).is_none()
            && line.shape(text).marker == Marker::Plain
            && !(starts_document && scan::is_title_line(text))
    }

    /// Force the held action if its lines so far would be read as a title page.
    fn check_title(&mut self) {
        let Some(held) = &mut self.held else {
            return;
        };
        let Some(from) = held.title_from else {
            return;
        };
        match scan::title_start(&self.out[from..], from == held.start) {
            TitleStart::Yes => {
                self.out.insert(held.start, '!');
                self.held = None;
            }
            TitleStart::No => held.title_from = None,
            // The next line starts after the line break.
            TitleStart::Undecided => held.title_from = Some(self.out.len() + 1),
        }
    }

    /// Decide whether the held block needs its forcing prefix, now that it is
    /// known what follows its first line: an empty line or equivalent, or a
    /// line of speech.
    fn resolve_held(&mut self, separated_after: bool, speech_after: bool) {
        let Some(held) = self.held.take() else {
            return;
        };
        let prefix = match held.kind {
            Kind::Scene if !separated_after || !held.separated => ".",
            Kind::Transition if !separated_after || !held.separated => "> ",
            Kind::Character if !speech_after || !held.separated => "@",
            Kind::Action if self.reads_as_other(&held, separated_after, speech_after) => "!",
            _ => return,
        };
        self.out.insert_str(held.start, prefix);
    }

    /// Whether the held action would be read as something else.
    fn reads_as_other(&self, held: &Held, separated_after: bool, speech_after: bool) -> bool {
        let text = &self.out[held.start..held.first_line_end];
        if scan::is_ws_only(text.as_bytes()) {
            return true;
        }
        let line = Line::of(text);
        let shape = line.shape(text);
        if shape.marker != Marker::Plain {
            return true;
        }
        if !held.separated {
            return false;
        }
        let set_off = !held.has_more_lines && separated_after;
        if scan::scene_prefix(&text[shape.start..shape.end]).is_some() {
            return set_off;
        }
        set_off && line.is_transition(text, shape.start)
            || (held.has_more_lines || speech_after) && line.is_character(text, shape.start)
    }

    fn delimiter(&mut self, delimiter: &str) {
        self.out.push_str(delimiter);
        self.at_line_start = false;
        self.line_is_empty = false;
    }

    fn line_break(&mut self) {
        let Some(frame) = &self.frame else {
            return;
        };
        match frame.kind {
            Kind::Action => {
                if let Some(held) = &mut self.held
                    && !held.has_more_lines
                {
                    held.first_line_end = self.out.len();
                    held.has_more_lines = true;
                }
                self.check_title();
                if self
                    .held
                    .as_ref()
                    .is_some_and(|held| held.title_from.is_none())
                {
                    self.resolve_held(false, false);
                }
            }
            Kind::Dialogue => {
                if self.line_is_empty {
                    self.out.push_str("  ");
                }
            }
            // The other elements are single lines.
            _ => {
                self.out.push(' ');
                return;
            }
        }
        self.out.push('\n');
        self.at_line_start = true;
        self.line_is_empty = true;
        if self.held.is_none() {
            self.flush();
        }
    }

    fn note(&mut self, text: &str) {
        self.out.push_str("[[");
        // Only text that didn't come from the parser can contain `]]`, or an
        // empty line without the two spaces that keep a note together.
        for (i, line) in text.split_inclusive('\n').enumerate() {
            let content = line.trim_end_matches(['\n', '\r']);
            let first_or_last = i == 0 || content.len() == line.len();
            if !first_or_last
                && scan::is_ws_only(content.as_bytes())
                && !scan::is_connecting(content.as_bytes())
            {
                self.out.push_str("  ");
            }
            if line.contains("]]") {
                self.out.push_str(&line.replace("]]", "] ]"));
            } else {
                self.out.push_str(line);
            }
        }
        if text.ends_with(']') {
            self.out.push(' ');
        }
        self.out.push_str("]]");
        self.at_line_start = false;
        self.line_is_empty = false;
    }

    fn boneyard(&mut self, text: &str) {
        self.out.push_str("/*");
        if text.contains("*/") {
            self.out.push_str(&text.replace("*/", "* /"));
        } else {
            self.out.push_str(text);
        }
        self.out.push_str("*/");
        self.line_is_empty = false;
    }

    /// Write text, escaping what would be read as markup.
    fn text(&mut self, text: &str) {
        let Some(kind) = self.frame.as_ref().map(|frame| frame.kind) else {
            return;
        };
        let mut previous = None;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let next = chars.peek().copied();
            let is_space = |c: Option<char>| matches!(c, Some(' ' | '\t'));
            // Notes may follow a closer.
            let ends_text = || chars.clone().all(|c| matches!(c, ' ' | '\t'));
            if c == '\n' || c == '\r' {
                if c == '\n' || next != Some('\n') {
                    self.line_break();
                }
                previous = Some(c);
                continue;
            }
            // At the end of `text`, what follows is unknown.
            let escape = match c {
                '*' | '_' => !(is_space(previous) && is_space(next)),
                '\\' => next.is_none_or(|n| n.is_ascii_punctuation()),
                '[' => matches!(next, None | Some('[')),
                '/' => next.is_none(),
                '#' if kind == Kind::Scene => ends_text(),
                '^' if kind == Kind::Character => ends_text(),
                '<' if kind == Kind::Transition => ends_text(),
                '#' | '=' | '>' | '!' | '~' | '@' => self.at_line_start,
                '.' => {
                    self.at_line_start
                        && next.is_none_or(|n| scan::can_force_scene(n.encode_utf8(&mut [0; 4])))
                }
                '(' => self.at_line_start && kind == Kind::Dialogue,
                _ => false,
            };
            if escape {
                self.out.push('\\');
            }
            self.out.push(c);
            self.line_is_empty = false;
            self.at_line_start &= is_space(Some(c));
            previous = Some(c);
        }
    }
}
