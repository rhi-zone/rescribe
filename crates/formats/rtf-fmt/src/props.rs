//! Control words kept verbatim, held so that a later setting of a property
//! replaces the earlier one instead of piling up.

use crate::lex::Token;
use std::fmt::Write as _;

/// Beyond this many entries new ones are appended without looking for an
/// earlier setting, which bounds the search.
pub(crate) const SEARCH_LIMIT: usize = 64;

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Props {
    items: Vec<Item>,
    /// Entry that following modifiers belong to (a border, a script run).
    segment: Option<usize>,
    /// Modifiers waiting for the word they apply to (tab kinds, before `\tx`).
    prefix: String,
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    key: String,
    rtf: String,
}

impl Props {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty() && self.prefix.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.find(key).map(|i| self.items[i].rtf.as_str())
    }

    pub(crate) fn set(&mut self, key: &str, rtf: String) {
        self.put(key, rtf);
    }

    pub(crate) fn remove(&mut self, key: &str) {
        if let Some(i) = self.find(key) {
            self.items.remove(i);
            self.segment = match self.segment {
                Some(s) if s == i => None,
                Some(s) if s > i => Some(s - 1),
                other => other,
            };
        }
    }

    /// Sets `key` and makes it the entry [`extend`](Self::extend) adds to.
    pub(crate) fn begin(&mut self, key: &str, rtf: String) {
        self.segment = Some(self.put(key, rtf));
    }

    /// Like [`begin`](Self::begin), for entries of which the last one says what
    /// the text is: an entry begun before moves to the end, with what was
    /// added to it.
    pub(crate) fn resume(&mut self, key: &str, rtf: String) {
        let item = match self.find(key) {
            Some(i) => self.items.remove(i),
            None => Item {
                key: key.to_string(),
                rtf,
            },
        };
        self.items.push(item);
        self.segment = Some(self.items.len() - 1);
    }

    /// Whether modifiers belong to one of the entries `keys`.
    pub(crate) fn is_in(&self, keys: &[&str]) -> bool {
        self.segment
            .is_some_and(|i| keys.contains(&self.items[i].key.as_str()))
    }

    /// Like [`extend`](Self::extend), for the last of the entries `keys`.
    /// Returns false if there is none.
    pub(crate) fn extend_last(&mut self, keys: &[&str], key: &str, rtf: &str) -> bool {
        let is_one = |i: &Item| keys.contains(&i.key.as_str());
        let Some(item) = self.items.iter_mut().rfind(|i| is_one(i)) else {
            return false;
        };
        set_word(&mut item.rtf, key, rtf);
        true
    }

    /// Adds to the entry last begun, keeping what is there.
    pub(crate) fn append(&mut self, key: &str, rtf: &str) {
        match self.segment {
            Some(i) => self.items[i].rtf.push_str(rtf),
            None => self.begin(key, rtf.to_string()),
        }
    }

    /// Adds a modifier to the entry last begun, or on its own if there is none.
    /// `rtf` replaces an earlier modifier `key` in the entry.
    pub(crate) fn extend(&mut self, key: &str, rtf: String) {
        let Some(i) = self.segment else {
            self.set(key, rtf);
            return;
        };
        set_word(&mut self.items[i].rtf, key, &rtf);
    }

    /// Takes modifier `key` out of the entry last begun.
    pub(crate) fn retract(&mut self, key: &str) {
        if let Some(i) = self.segment
            && let Some(range) = find_word(&self.items[i].rtf, key)
        {
            self.items[i].rtf.replace_range(range, "");
        }
    }

    pub(crate) fn push_prefix(&mut self, rtf: &str) {
        self.prefix.push_str(rtf);
    }

    /// Sets `key` to the waiting prefix followed by `rtf`.
    pub(crate) fn set_prefixed(&mut self, key: &str, rtf: &str) {
        let mut full = std::mem::take(&mut self.prefix);
        full.push_str(rtf);
        self.set(key, full);
    }

    pub(crate) fn render(&self) -> String {
        self.render_without(&[])
    }

    pub(crate) fn render_without(&self, keys: &[&str]) -> String {
        let kept = self
            .items
            .iter()
            .filter(|i| !keys.contains(&i.key.as_str()));
        let mut out: String = kept.map(|i| i.rtf.as_str()).collect();
        out.push_str(&self.prefix);
        out
    }

    fn find(&self, key: &str) -> Option<usize> {
        self.items
            .iter()
            .take(SEARCH_LIMIT)
            .position(|i| i.key == key)
    }

    fn put(&mut self, key: &str, rtf: String) -> usize {
        if let Some(i) = self.find(key) {
            self.items[i].rtf = rtf;
            return i;
        }
        self.items.push(Item {
            key: key.to_string(),
            rtf,
        });
        self.items.len() - 1
    }
}

/// Puts the control word `name` given by `word` in the place of an earlier one.
fn set_word(rtf: &mut String, name: &str, word: &str) {
    match find_word(rtf, name) {
        Some(range) => rtf.replace_range(range, word),
        None => rtf.push_str(word),
    }
}

/// Where control word `name` is in `rtf`, which has nothing but control words.
fn find_word(rtf: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    for word in rtf.split_inclusive('\\') {
        let end = start + word.trim_end_matches('\\').len();
        let is_it = word
            .strip_prefix(name)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphabetic()));
        if start > 0 && is_it {
            return Some(start - 1..end);
        }
        start += word.len();
    }
    None
}

/// Parameter of the last control word `name` in `rtf`, outside of groups. The
/// outer `None` says that there is no such word.
pub(crate) fn word_param(rtf: &str, name: &str) -> Option<Option<i32>> {
    let mut depth = 0usize;
    let mut found = None;
    for (token, _) in crate::lex::tokens(rtf.as_bytes()) {
        match token {
            Token::Open => depth += 1,
            Token::Close => depth = depth.saturating_sub(1),
            Token::Word { name: n, param } if depth == 0 && n == name => found = Some(param),
            _ => {}
        }
    }
    found
}

pub(crate) fn has_word(rtf: &str, name: &str) -> bool {
    word_param(rtf, name).is_some()
}

/// `\name` or `\nameN`, without a delimiter.
pub(crate) fn control(name: &str, param: Option<i32>) -> String {
    let mut out = String::with_capacity(name.len() + 8);
    push_control(&mut out, name, param);
    out
}

pub(crate) fn push_control(out: &mut String, name: &str, param: Option<i32>) {
    out.push('\\');
    out.push_str(name);
    if let Some(n) = param {
        let _ = write!(out, "{n}");
    }
}

/// Whether text placed directly after `rtf` would be read as part of its last
/// control word.
pub(crate) fn needs_delimiter(rtf: &str) -> bool {
    // No control word with its parameter is longer than this.
    let bytes = &rtf.as_bytes()[rtf.len().saturating_sub(128)..];
    let trim =
        |b: &[u8], pred: fn(&u8) -> bool| b.iter().rposition(|c| !pred(c)).map_or(0, |i| i + 1);
    let mut end = trim(bytes, u8::is_ascii_digit);
    if end > 0 && end < bytes.len() && bytes[end - 1] == b'-' {
        end -= 1;
    }
    let name = trim(&bytes[..end], u8::is_ascii_alphabetic);
    // An even number of backslashes is all escaped backslashes.
    let slashes = name - trim(&bytes[..name], |b| *b == b'\\');
    name < end && slashes % 2 == 1
}

/// Appends RTF source, separating it from a control word it would run into.
pub(crate) fn push_rtf(out: &mut String, rtf: &str) {
    let joins = |c: char| c.is_ascii_alphanumeric() || c == ' ' || c == '-';
    if rtf.starts_with(joins) && needs_delimiter(out) {
        out.push(' ');
    }
    out.push_str(rtf);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_settings_replace_earlier_ones() {
        let mut p = Props::default();
        p.set("li", control("li", Some(720)));
        p.begin("brdrb", control("brdrb", None));
        p.extend("brdrs", control("brdrs", None));
        p.set("li", control("li", Some(360)));
        p.push_prefix("\\tqr");
        p.set_prefixed("tx9", "\\tx9");
        assert_eq!(p.render(), "\\li360\\brdrb\\brdrs\\tqr\\tx9");
        p.remove("li");
        p.extend("brdrw", control("brdrw", Some(10)));
        assert_eq!(p.render(), "\\brdrb\\brdrs\\brdrw10\\tqr\\tx9");
    }

    /// The specification gives runs as `\rtlch … \ltrch TEXT` and
    /// `\hich … \dbch … \loch TEXT`: what the text is comes last.
    #[test]
    fn a_resumed_run_comes_last() {
        let mut p = Props::default();
        for (run, font) in [("loch", 1), ("hich", 2), ("dbch", 3)] {
            p.resume(run, control(run, None));
            p.extend("af", control("af", Some(font)));
        }
        p.resume("loch", control("loch", None));
        assert_eq!(p.render(), "\\hich\\af2\\dbch\\af3\\loch\\af1");
        assert!(p.is_in(&["loch"]));
        p.retract("af");
        assert_eq!(p.render(), "\\hich\\af2\\dbch\\af3\\loch");
        assert_eq!(p.render_without(&["hich", "dbch"]), "\\loch");
    }

    #[test]
    fn words_are_matched_whole() {
        let rtf = r"\lin5\lisb6{\li7}\brdrbar";
        assert!(!has_word(rtf, "li"));
        assert!(!has_word(rtf, "brdrb"));
        assert_eq!(word_param(rtf, "lin"), Some(Some(5)));
    }

    #[test]
    fn delimiters() {
        for (rtf, expected) in [
            ("\\page", true),
            ("\\li-720", true),
            ("{\\page}", false),
            ("\\'ab", false),
            ("\\'12", false),
            ("\\u-10179?", false),
            ("\\\\abc", false),
        ] {
            assert_eq!(needs_delimiter(rtf), expected, "{rtf}");
        }
    }
}
