//! The SGR rendition: applying parameters to it and deriving parameters from it.
//!
//! Codes 0-65 are ECMA-48 8.3.117. The rest are de facto extensions: 73-75
//! (mintty), 90-107 (aixterm), 58/59 and the `4:n` subparameters (kitty, VTE).
//! Colon-separated colors are ITU-T T.416 13.1.8.

use crate::ast::CursorSaveForm;
use crate::events::Event;

/// A color selected by SGR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    /// Palette entries 0-7, selected by 30-37 / 40-47. Not valid for
    /// [`Style::underline_color`].
    Standard(u8),
    /// The high-intensity colors 0-7, selected by 90-97 / 100-107. Not valid
    /// for [`Style::underline_color`].
    Bright(u8),
    /// 256-color palette index.
    Palette(u8),
    Rgb(u8, u8, u8),
}

/// An underline that is neither a plain single nor a double line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnderlineShape {
    Curly,
    Dotted,
    Dashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    Framed,
    Encircled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    Super,
    Sub,
}

/// The full SGR rendition at one point in the stream. The default is the state
/// after a reset; a `None` color is the terminal's default color.
///
/// `blink`/`rapid_blink` and `underline`/`double_underline` are each mutually
/// exclusive: the later code replaces the earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub fraktur: bool,
    pub underline: bool,
    pub double_underline: bool,
    /// Only meaningful with `underline`.
    pub underline_shape: Option<UnderlineShape>,
    pub blink: bool,
    pub rapid_blink: bool,
    pub reverse: bool,
    pub hidden: bool,
    pub strikethrough: bool,
    pub overline: bool,
    pub proportional: bool,
    /// Alternative font 1-9; 0 is the primary font.
    pub font: u8,
    pub frame: Option<Frame>,
    /// The ideogram attribute set by SGR 60-64, as that code.
    pub ideogram: Option<u8>,
    pub script: Option<Script>,
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub underline_color: Option<Color>,
}

impl Style {
    /// True when no attributes are set (equivalent to SGR 0).
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Parameters that establish exactly this style from any previous one.
    pub fn sgr_params(&self) -> String {
        let mut params = String::from("0");
        for (_, code) in self.codes() {
            params.push(';');
            params.push_str(&code);
        }
        params
    }

    /// Parameters that turn `self` into `to`, or `None` if they're equal.
    pub(crate) fn transition(&self, to: &Style) -> Option<String> {
        if self == to {
            return None;
        }
        let (old, new) = (self.codes(), to.codes());
        // An attribute's "off" code can clear others with it (22, 23), so
        // turning anything off goes through a reset.
        if old
            .iter()
            .any(|(slot, _)| !new.iter().any(|(s, _)| s == slot))
        {
            return Some(to.sgr_params());
        }
        let added: Vec<String> = new
            .into_iter()
            .filter(|entry| !old.contains(entry))
            .map(|(_, code)| code)
            .collect();
        (!added.is_empty()).then(|| added.join(";"))
    }

    /// The code for each attribute that is set, keyed by the attribute.
    fn codes(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        let mut set = |on: bool, slot: &'static str, code: &str| {
            if on {
                out.push((slot, code.to_string()));
            }
        };
        set(self.bold, "bold", "1");
        set(self.dim, "dim", "2");
        set(self.italic, "italic", "3");
        set(self.fraktur, "fraktur", "20");
        if self.double_underline {
            set(true, "underline", "21");
        } else {
            let code = match self.underline_shape {
                None => "4",
                Some(UnderlineShape::Curly) => "4:3",
                Some(UnderlineShape::Dotted) => "4:4",
                Some(UnderlineShape::Dashed) => "4:5",
            };
            set(self.underline, "underline", code);
        }
        if self.rapid_blink {
            set(true, "blink", "6");
        } else {
            set(self.blink, "blink", "5");
        }
        set(self.reverse, "reverse", "7");
        set(self.hidden, "hidden", "8");
        set(self.strikethrough, "strikethrough", "9");
        set(
            self.font != 0,
            "font",
            &(10 + u32::from(self.font)).to_string(),
        );
        set(self.proportional, "proportional", "26");
        if let Some(frame) = self.frame {
            let code = match frame {
                Frame::Framed => "51",
                Frame::Encircled => "52",
            };
            set(true, "frame", code);
        }
        set(self.overline, "overline", "53");
        if let Some(code) = self.ideogram {
            set(true, "ideogram", &code.to_string());
        }
        if let Some(script) = self.script {
            let code = match script {
                Script::Super => "73",
                Script::Sub => "74",
            };
            set(true, "script", code);
        }
        for (slot, base, color) in [
            ("fg", 30, self.fg),
            ("bg", 40, self.bg),
            ("underline color", 50, self.underline_color),
        ] {
            if let Some(color) = color {
                let code = match color {
                    Color::Standard(n) => (base + u32::from(n)).to_string(),
                    Color::Bright(n) => (base + 60 + u32::from(n)).to_string(),
                    Color::Palette(n) => format!("{};5;{n}", base + 8),
                    Color::Rgb(r, g, b) => format!("{};2;{r};{g};{b}", base + 8),
                };
                set(true, slot, &code);
            }
        }
        out
    }

    /// Apply SGR parameters, calling `unknown` for each code that is
    /// undefined or malformed. Such codes leave the style alone.
    pub(crate) fn apply(&mut self, params: &str, mut unknown: impl FnMut()) {
        let mut codes = params.split(';');
        while let Some(code) = codes.next() {
            if let Some((code, sub)) = code.split_once(':') {
                if self.apply_subparams(code, sub).is_none() {
                    unknown();
                }
                continue;
            }
            let Some(n) = number(code) else {
                unknown();
                continue;
            };
            match n {
                0 => *self = Style::default(),
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.set_underline(true, false, None),
                5 => (self.blink, self.rapid_blink) = (true, false),
                6 => (self.blink, self.rapid_blink) = (false, true),
                7 => self.reverse = true,
                8 => self.hidden = true,
                9 => self.strikethrough = true,
                10..=19 => self.font = (n - 10) as u8,
                20 => self.fraktur = true,
                21 => self.set_underline(false, true, None),
                22 => (self.bold, self.dim) = (false, false),
                23 => (self.italic, self.fraktur) = (false, false),
                24 => self.set_underline(false, false, None),
                25 => (self.blink, self.rapid_blink) = (false, false),
                26 => self.proportional = true,
                27 => self.reverse = false,
                28 => self.hidden = false,
                29 => self.strikethrough = false,
                30..=37 => self.fg = Some(Color::Standard((n - 30) as u8)),
                39 => self.fg = None,
                40..=47 => self.bg = Some(Color::Standard((n - 40) as u8)),
                49 => self.bg = None,
                50 => self.proportional = false,
                51 => self.frame = Some(Frame::Framed),
                52 => self.frame = Some(Frame::Encircled),
                53 => self.overline = true,
                54 => self.frame = None,
                55 => self.overline = false,
                59 => self.underline_color = None,
                60..=64 => self.ideogram = Some(n as u8),
                65 => self.ideogram = None,
                73 => self.script = Some(Script::Super),
                74 => self.script = Some(Script::Sub),
                75 => self.script = None,
                90..=97 => self.fg = Some(Color::Bright((n - 90) as u8)),
                100..=107 => self.bg = Some(Color::Bright((n - 100) as u8)),
                38 | 48 | 58 => match next_color(&mut codes) {
                    Some(color) => self.set_color(n, color),
                    None => unknown(),
                },
                _ => unknown(),
            }
        }
    }

    fn apply_subparams(&mut self, code: &str, sub: &str) -> Option<()> {
        match number(code)? {
            4 => match number(sub)? {
                0 => self.set_underline(false, false, None),
                1 => self.set_underline(true, false, None),
                2 => self.set_underline(false, true, None),
                3 => self.set_underline(true, false, Some(UnderlineShape::Curly)),
                4 => self.set_underline(true, false, Some(UnderlineShape::Dotted)),
                5 => self.set_underline(true, false, Some(UnderlineShape::Dashed)),
                _ => return None,
            },
            n @ (38 | 48 | 58) => {
                let mut fields = sub.split(':');
                // T.416 puts a color space ID before the components. Early
                // implementations left it out, so three fields are just r:g:b.
                if sub.starts_with("2:") && fields.clone().count() > 4 {
                    fields.next();
                    fields.next();
                    self.set_color(n, next_rgb(&mut fields)?);
                } else {
                    self.set_color(n, next_color(&mut fields)?);
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn set_underline(&mut self, single: bool, double: bool, shape: Option<UnderlineShape>) {
        self.underline = single;
        self.double_underline = double;
        self.underline_shape = shape;
    }

    /// Take over from `saved` the attributes that `mask` selects, a bit set of
    /// XTPUSHSGR parameters.
    fn restore_attributes(&mut self, saved: &Style, mask: u32) {
        if mask == u32::MAX {
            *self = *saved;
            return;
        }
        let selected = |n: u32| mask & (1 << n) != 0;
        if selected(1) {
            self.bold = saved.bold;
        }
        if selected(2) {
            self.dim = saved.dim;
        }
        if selected(3) {
            self.italic = saved.italic;
        }
        if selected(4) {
            self.underline = saved.underline;
            self.underline_shape = saved.underline_shape;
            self.double_underline &= !saved.underline;
        }
        if selected(5) {
            (self.blink, self.rapid_blink) = (saved.blink, saved.rapid_blink);
        }
        if selected(7) {
            self.reverse = saved.reverse;
        }
        if selected(8) {
            self.hidden = saved.hidden;
        }
        if selected(9) {
            self.strikethrough = saved.strikethrough;
        }
        if selected(21) {
            self.double_underline = saved.double_underline;
            if saved.double_underline {
                self.underline = false;
                self.underline_shape = None;
            }
        }
        if selected(30) {
            self.fg = saved.fg;
        }
        if selected(31) {
            self.bg = saved.bg;
        }
    }

    fn set_color(&mut self, code: u32, color: Color) {
        match code {
            38 => self.fg = Some(color),
            48 => self.bg = Some(color),
            _ => self.underline_color = Some(color),
        }
    }
}

/// An omitted parameter is 0, the default for SGR.
fn number(s: &str) -> Option<u32> {
    if s.is_empty() {
        Some(0)
    } else {
        s.parse().ok()
    }
}

fn next_color<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<Color> {
    match number(fields.next()?)? {
        2 => next_rgb(fields),
        5 => next_component(fields).map(Color::Palette),
        _ => None,
    }
}

fn next_rgb<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<Color> {
    // Take all three before rejecting any, so that a bad component's
    // neighbors aren't read as SGR codes.
    let rgb = [
        next_component(fields),
        next_component(fields),
        next_component(fields),
    ];
    Some(Color::Rgb(rgb[0]?, rgb[1]?, rgb[2]?))
}

fn next_component<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<u8> {
    number(fields.next()?)?.try_into().ok()
}

/// The rendition a terminal would hold, for the reader and the writer alike.
///
/// Where ECMA-48 is silent this follows xterm. Two rare ways to change the
/// rendition are not followed: mode 1046, which disables the alternate screen,
/// and XTSAVE and XTRESTORE of modes 1048 and 1049.
#[derive(Debug, Default)]
pub(crate) struct StyleState {
    pub(crate) current: Style,
    /// What DECRC restores, on the main and on the alternate screen.
    saved: [Style; 2],
    alternate: bool,
    /// Mode 69, in which `CSI s` sets margins instead of saving the cursor.
    margins: bool,
    /// The XTPUSHSGR stack: the style, and the parameters that say which of its
    /// attributes to restore, as a bit set.
    pushed: [(Style, u32); MAX_PUSHED],
    /// Can exceed the stack, as pushes onto a full one still need their pops.
    push_depth: usize,
}

/// xterm's limit.
const MAX_PUSHED: usize = 10;

impl StyleState {
    pub(crate) fn save(&mut self) {
        self.saved[usize::from(self.alternate)] = self.current;
    }

    /// Save for `CSI s`.
    pub(crate) fn save_csi(&mut self) {
        if !self.margins {
            self.save();
        }
    }

    pub(crate) fn restore(&mut self) {
        self.current = self.saved[usize::from(self.alternate)];
    }

    /// Follow the escape sequences that affect the rendition without being
    /// modeled themselves.
    pub(crate) fn raw_escape(&mut self, content: &str) {
        if content == "\x1bc" {
            // RIS
            *self = StyleState::default();
            return;
        }
        let Some(sequence) = content.strip_prefix("\x1b[") else {
            return;
        };
        if let Some(modes) = sequence.strip_prefix('?') {
            if let Some(modes) = modes.strip_suffix('h') {
                modes.split(';').for_each(|mode| self.set_mode(mode));
            } else if let Some(modes) = modes.strip_suffix('l') {
                modes.split(';').for_each(|mode| self.reset_mode(mode));
            }
            return;
        }
        match sequence {
            // DECSTR
            "!p" => {
                self.current = Style::default();
                self.save();
                self.margins = false;
            }
            // XTPOPSGR
            "#}" | "#q" => {
                if let Some(depth) = self.push_depth.checked_sub(1) {
                    self.push_depth = depth;
                    if let Some((style, mask)) = self.pushed.get(depth) {
                        self.current.restore_attributes(style, *mask);
                    }
                }
            }
            // XTPUSHSGR
            _ => {
                if let Some(params) = sequence
                    .strip_suffix("#{")
                    .or_else(|| sequence.strip_suffix("#p"))
                {
                    if let Some(entry) = self.pushed.get_mut(self.push_depth) {
                        *entry = (self.current, push_mask(params));
                    }
                    self.push_depth = self.push_depth.saturating_add(1);
                }
            }
        }
    }

    fn set_mode(&mut self, mode: &str) {
        match mode {
            "69" => self.margins = true,
            "1048" => self.save(),
            "47" | "1047" => self.alternate = true,
            "1049" => {
                self.save();
                self.alternate = true;
            }
            _ => {}
        }
    }

    fn reset_mode(&mut self, mode: &str) {
        match mode {
            "69" => self.margins = false,
            "1048" => self.restore(),
            "47" | "1047" => self.alternate = false,
            "1049" => {
                self.alternate = false;
                self.restore();
            }
            _ => {}
        }
    }

    pub(crate) fn observe(&mut self, event: &Event<'_>) {
        match event {
            Event::SetStyle { style, .. } => self.current = *style,
            Event::SaveCursor(CursorSaveForm::Dec) => self.save(),
            Event::SaveCursor(CursorSaveForm::Csi) => self.save_csi(),
            Event::RestoreCursor(_) => self.restore(),
            Event::RawEscape(raw) => self.raw_escape(raw),
            _ => {}
        }
    }
}

/// The attributes that XTPUSHSGR parameters select, with bit `n` for parameter
/// `n`. Without parameters that is all of them.
fn push_mask(params: &str) -> u32 {
    if params.is_empty() {
        return u32::MAX;
    }
    params
        .split(';')
        .filter_map(number)
        .map(|n| match n {
            // The numbers for the colors before xterm changed them.
            10 => 30,
            11 => 31,
            _ => n,
        })
        .filter(|n| (1..32).contains(n))
        .fold(0, |mask, n| mask | 1 << n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(params: &str) -> (Style, usize) {
        let mut style = Style::default();
        let mut unknown = 0;
        style.apply(params, || unknown += 1);
        (style, unknown)
    }

    #[test]
    fn colors_in_every_form() {
        let orange = Some(Color::Rgb(255, 128, 0));
        for params in [
            "38;2;255;128;0",
            "38:2:255:128:0",
            "38:2::255:128:0",
            "38:2:1:255:128:0",
        ] {
            assert_eq!(
                apply(params),
                (
                    Style {
                        fg: orange,
                        ..Style::default()
                    },
                    0
                )
            );
        }
        assert_eq!(apply("48;5;196").0.bg, Some(Color::Palette(196)));
        assert_eq!(apply("48:5:196").0.bg, Some(Color::Palette(196)));
    }

    #[test]
    fn malformed_colors_are_reported_and_ignored() {
        for params in ["38", "38;5", "38;5;256", "38;2;1;2", "38;2;1;999;3", "38;9"] {
            assert_eq!(apply(params), (Style::default(), 1), "{params}");
        }
    }

    #[test]
    fn reset_then_set_in_one_sequence() {
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        assert_eq!(apply("3;0;1"), (bold, 0));
        assert_eq!(apply("01"), (bold, 0));
    }

    /// Whether text after `input` is bold.
    fn ends_bold(input: &str) -> bool {
        let (doc, _) = crate::parse::parse(format!("{input}x").as_bytes());
        matches!(doc.nodes.last(), Some(crate::AnsiNode::Text { style, .. }) if style.bold)
    }

    #[test]
    fn saved_renditions_are_restored() {
        assert!(ends_bold("\x1b[1m\x1b[?1049h\x1b[0m\x1b[?1049l"));
        assert!(ends_bold("\x1b[1m\x1b[?1048h\x1b[0m\x1b[?25;1048l"));
        // The alternate screen has a saved cursor of its own.
        assert!(ends_bold("\x1b[1m\x1b[?1049h\x1b[0m\x1b7\x1b[?1049l"));
        assert!(ends_bold("\x1b[1m\x1b[#{\x1b[0m\x1b[#}"));
        assert!(!ends_bold("\x1b[1m\x1b[#{\x1b[#{\x1b[0m\x1b[#{\x1b[#}"));
        // Pushes beyond the limit are popped without effect.
        let (push, pop) = ("\x1b[#{", "\x1b[#}");
        let deep = format!("\x1b[1m{}\x1b[0m{push}{pop}", push.repeat(MAX_PUSHED));
        assert!(!ends_bold(&deep));
        assert!(ends_bold(&format!("{deep}{pop}")));
        assert!(!ends_bold("\x1b[1m\x1b7\x1bc\x1b8"));
        assert!(!ends_bold("\x1b[1m\x1b[!p"));
    }

    #[test]
    fn csi_s_and_u_save_the_rendition_too() {
        assert!(ends_bold("\x1b[1m\x1b[s\x1b[0m\x1b[u"));
        // They share the saved cursor with DECSC and DECRC.
        assert!(ends_bold("\x1b[1m\x1b7\x1b[0m\x1b[u"));
        assert!(ends_bold("\x1b[1m\x1b[s\x1b[0m\x1b8"));
        // With left and right margins enabled, CSI s sets those.
        assert!(!ends_bold("\x1b[1m\x1b[?69h\x1b[s\x1b[u"));
        assert!(ends_bold("\x1b[1m\x1b[?69h\x1b[?69l\x1b[s\x1b[0m\x1b[u"));
    }

    #[test]
    fn a_partial_push_restores_what_it_lists() {
        let style_after = |input: &str| {
            let (doc, _) = crate::parse::parse(format!("{input}x").as_bytes());
            match doc.nodes.last() {
                Some(crate::AnsiNode::Text { style, .. }) => *style,
                other => panic!("no text after {input:?}: {other:?}"),
            }
        };
        let all = "\x1b[1;2;3;4;5;7;8;9;31;42m";
        for (param, expected) in [
            ("1", "1"),
            ("2", "2"),
            ("3", "3"),
            ("4", "4"),
            ("5", "5"),
            ("7", "7"),
            ("8", "8"),
            ("9", "9"),
            ("30", "31"),
            ("31", "42"),
            ("10", "31"),
            ("11", "42"),
            ("1;3", "1;3"),
            ("0", "0"),
            ("99", "0"),
        ] {
            assert_eq!(
                style_after(&format!("{all}\x1b[{param}#{{\x1b[0m\x1b[#}}")),
                apply(expected).0,
                "{param}"
            );
        }
        assert_eq!(
            style_after("\x1b[21m\x1b[21#p\x1b[4m\x1b[#q"),
            apply("21").0
        );
        // What it doesn't list stays as it is, and what was off is turned off.
        assert_eq!(style_after("\x1b[1#{\x1b[1;3m\x1b[#}"), apply("3").0);
    }

    #[test]
    fn transition_parameters_reach_the_target() {
        let styles: Vec<Style> = [
            "0",
            "1",
            "1;31",
            "4",
            "21",
            "4:3",
            "4:4;58;5;9",
            "5",
            "6",
            "2;20",
            "73",
            "74",
            "11;26;52;61;53",
            "3;7;8;9;38;2;1;2;3;104",
        ]
        .iter()
        .map(|p| apply(p).0)
        .collect();
        for from in &styles {
            for to in &styles {
                let mut style = *from;
                if let Some(params) = from.transition(to) {
                    style.apply(&params, || panic!("unknown code in {params}"));
                }
                assert_eq!(style, *to);
            }
        }
    }
}
