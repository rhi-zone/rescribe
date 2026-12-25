//! The inline scanner shared by all reader APIs.
//!
//! Zim's inline syntax has no true nesting: the first construct that opens
//! and closes wins, and it ends at the first closing delimiter after it,
//! whatever lies between. So an element can't contain another of its own
//! kind, and nesting is at most as deep as there are kinds. [`Scanner::next`]
//! finds one construct; consumers recurse into the range of its content.

use std::ops::Range;

/// Characters that end a URL's sentence rather than belong to the URL.
const TRAILING_PUNCTUATION: &[char] = &['?', '!', '.', ',', ':', '*', '_', '~', '\'', '"'];

/// Options Zim knows on an image; other query strings are part of the URL.
const IMAGE_OPTIONS: [&str; 5] = ["id", "width", "height", "type", "href"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Subscript,
    Superscript,
}

/// A construct, with the ranges of its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Construct {
    Styled(Style, Range<usize>),
    Code(Range<usize>),
    Link {
        url: Range<usize>,
        label: Option<Range<usize>>,
    },
    Autolink,
    Image {
        url: Range<usize>,
        options: Option<Range<usize>>,
        alt: Option<Range<usize>>,
    },
    Anchor(Range<usize>),
    Tag(Range<usize>),
}

#[derive(Debug, Clone, Copy)]
enum Closer {
    Bold,
    Italic,
    Underline,
    Strikethrough,
    Code,
    Brace,
    Link,
    Image,
}

const CLOSERS: usize = 8;

impl Closer {
    fn delimiter(self) -> &'static [u8] {
        match self {
            Closer::Bold => b"**",
            Closer::Italic => b"//",
            Closer::Underline => b"__",
            Closer::Strikethrough => b"~~",
            Closer::Code => b"''",
            Closer::Brace => b"}",
            Closer::Link => b"]]",
            Closer::Image => b"}}",
        }
    }
}

/// Scans one line of text. Positions must be visited in increasing order,
/// except that content may be scanned after the construct around it; the
/// cached searches below then cost time linear in the line's length.
pub(crate) struct Scanner<'t> {
    text: &'t str,
    /// For each [`Closer`], the first one at or after the last position
    /// searched from; `usize::MAX` if there is none.
    closers: [Option<usize>; CLOSERS],
    /// No email address starts before this position.
    no_email_before: usize,
    /// No URL starts before this position.
    no_url_before: usize,
    /// Links without a target, which are left as text.
    pub empty_links: Vec<Range<usize>>,
}

impl<'t> Scanner<'t> {
    pub fn new(text: &'t str) -> Self {
        Scanner {
            text,
            closers: [None; CLOSERS],
            no_email_before: 0,
            no_url_before: 0,
            empty_links: Vec::new(),
        }
    }

    /// Finds the first construct at or after `pos` in `region`. Everything
    /// before it is text. In a link's label, links, images and anchors aren't
    /// recognized.
    pub fn next(
        &mut self,
        pos: usize,
        region: &Range<usize>,
        in_label: bool,
    ) -> Option<(Range<usize>, Construct)> {
        let bytes = self.text.as_bytes();
        let mut at = pos;
        while at < region.end {
            let c = self.text[at..].chars().next()?;
            if !in_label && let Some(end) = self.autolink(at, c, region) {
                return Some((at..end, Construct::Autolink));
            }
            let rest = &bytes[at..region.end];
            let found = match c {
                '[' if !in_label && opens(rest, b"[[") => match self.link(at, region.end) {
                    Some((end, Some(link))) => Some((end, link)),
                    Some((end, None)) => {
                        self.empty_links.push(at..end);
                        at = end;
                        continue;
                    }
                    None => None,
                },
                '{' if !in_label && rest.starts_with(b"{{") => self
                    .anchor(at, region.end)
                    .or_else(|| self.image(at, region.end)),
                '@' => self.tag(at, region),
                '/' => self.styled(at, region.end, Style::Italic),
                '*' => self.styled(at, region.end, Style::Bold),
                '_' if rest.starts_with(b"_{") => self.script(at, region.end, Style::Subscript),
                '_' => self.styled(at, region.end, Style::Underline),
                '^' if rest.starts_with(b"^{") => self.script(at, region.end, Style::Superscript),
                '~' => self.styled(at, region.end, Style::Strikethrough),
                '\'' if opens(rest, b"''") => self
                    .closer(Closer::Code, at + 2, region.end)
                    .map(|end| (end + 2, Construct::Code(at + 2..end))),
                _ => None,
            };
            if let Some((end, construct)) = found {
                return Some((at..end, construct));
            }
            at += c.len_utf8();
        }
        None
    }

    /// The first closing delimiter that starts at or after `from` and ends by
    /// `end`.
    fn closer(&mut self, closer: Closer, from: usize, end: usize) -> Option<usize> {
        let delimiter = closer.delimiter();
        let at = match self.closers[closer as usize] {
            Some(at) if at >= from => at,
            _ => {
                let bytes = self.text.as_bytes();
                let at = (from..bytes.len())
                    .find(|&at| {
                        bytes[at..].starts_with(delimiter)
                            // The slashes of `http://` don't close italics.
                            && !(matches!(closer, Closer::Italic) && bytes[at - 1] == b':')
                    })
                    .unwrap_or(usize::MAX);
                self.closers[closer as usize] = Some(at);
                at
            }
        };
        (at < end && at + delimiter.len() <= end).then_some(at)
    }

    fn styled(&mut self, at: usize, end: usize, style: Style) -> Option<(usize, Construct)> {
        let closer = match style {
            Style::Bold => Closer::Bold,
            Style::Italic => Closer::Italic,
            Style::Underline => Closer::Underline,
            Style::Strikethrough => Closer::Strikethrough,
            Style::Subscript | Style::Superscript => return None,
        };
        if !opens(&self.text.as_bytes()[at..end], closer.delimiter()) {
            return None;
        }
        let close = self.closer(closer, at + 2, end)?;
        Some((close + 2, Construct::Styled(style, at + 2..close)))
    }

    /// `_{text}` or `^{text}`. The content has at least one character, which
    /// may be a brace but not a tilde.
    fn script(&mut self, at: usize, end: usize, style: Style) -> Option<(usize, Construct)> {
        if at + 2 >= end || self.text.as_bytes()[at + 2] == b'~' {
            return None;
        }
        let close = self.closer(Closer::Brace, at + 3, end)?;
        Some((close + 1, Construct::Styled(style, at + 2..close)))
    }

    /// A `[[target]]` or `[[target|label]]` link; the inner option is `None`
    /// if it has no target.
    fn link(&mut self, at: usize, end: usize) -> Option<(usize, Option<Construct>)> {
        let close = self.closer(Closer::Link, at + 2, end)?;
        let bytes = self.text.as_bytes();
        let brackets = bytes[close..end].iter().take_while(|&&b| b == b']').count();
        // Of a longer run of brackets the last two close the link, but then
        // brackets that match none in the text are given back.
        let extra = brackets - 2;
        let mut close = close + extra;
        let trim = |range: Range<usize>| {
            let pipes =
                |bytes: &mut dyn Iterator<Item = &u8>| bytes.take_while(|&&b| b == b'|').count();
            let start = range.start + pipes(&mut bytes[range.clone()].iter());
            let end = range.end - pipes(&mut bytes[start..range.end].iter().rev());
            start..end
        };
        let mut url = trim(at + 2..close);
        let mut label = None;
        if let Some(pipe) = self.text[url.clone()].find('|') {
            let pipe = url.start + pipe;
            label = Some(trim(pipe + 1..url.end));
            url.end = pipe;
        }
        let shown = label.as_mut().unwrap_or(&mut url);
        if extra > 0 && shown.end == close {
            let text = &bytes[shown.clone()];
            let count = |bracket| text.iter().filter(|&&b| b == bracket).count();
            let unmatched = count(b']').saturating_sub(count(b'['));
            let returned = unmatched.min(extra).min(text.len());
            shown.end -= returned;
            close -= returned;
        }
        let label = label.filter(|label| !label.is_empty());
        let link = if label.is_none() && self.text[url.clone()].trim().is_empty() {
            None
        } else {
            Some(Construct::Link { url, label })
        };
        Some((close + 2, link))
    }

    fn anchor(&self, at: usize, end: usize) -> Option<(usize, Construct)> {
        let rest = self.text[at..end].strip_prefix("{{id:")?;
        let name = rest.trim_start();
        let len = name
            .find(|c| !(is_word(c) || c == '-'))
            .unwrap_or(name.len());
        let start = end - name.len();
        let after = name[len..].trim_start().strip_prefix("}}")?;
        if name.len() == rest.len() || name.starts_with('-') || name[..len].chars().count() < 2 {
            return None;
        }
        Some((end - after.len(), Construct::Anchor(start..start + len)))
    }

    fn image(&mut self, at: usize, end: usize) -> Option<(usize, Construct)> {
        if !opens(&self.text.as_bytes()[at..end], b"{{") {
            return None;
        }
        let close = self.closer(Closer::Image, at + 2, end)?;
        let mut url = at + 2..close;
        let mut alt = None;
        if let Some(pipe) = self.text[url.clone()].find('|') {
            let pipe = url.start + pipe;
            alt = Some(pipe + 1..close);
            url.end = pipe;
        }
        let mut options = None;
        if let Some(question) = self.text[url.clone()].find('?')
            && question > 0
        {
            let question = url.start + question;
            let query = question + 1..url.end;
            if let Some((name, _)) = self.text[query.clone()].split_once('=')
                && IMAGE_OPTIONS.contains(&name)
            {
                url.end = question;
                options = Some(query);
            }
        }
        Some((close + 2, Construct::Image { url, options, alt }))
    }

    /// `@name` after whitespace or at the start of the region.
    fn tag(&self, at: usize, region: &Range<usize>) -> Option<(usize, Construct)> {
        if let Some(before) = self.text[region.start..at].chars().next_back()
            && !before.is_whitespace()
        {
            return None;
        }
        let name = at + 1..at + 1 + word_len(&self.text[at + 1..region.end]);
        (!name.is_empty()).then_some((name.end, Construct::Tag(name)))
    }

    /// The end of the bare URL, email address or `file:` URI that starts at
    /// `at`, by the rules GitHub Flavored Markdown uses, except that any URL
    /// scheme and single-label hosts are accepted.
    fn autolink(&mut self, at: usize, c: char, region: &Range<usize>) -> Option<usize> {
        if !is_email_char(c) {
            return None;
        }
        let text = &self.text[at..region.end];
        if !text.starts_with("__") {
            if at >= self.no_url_before
                && is_word(c)
                && !self.text[region.start..at]
                    .chars()
                    .next_back()
                    .is_some_and(is_word)
                && let Some(len) = self.url(at, text)
            {
                return Some(at + len);
            }
            if at >= self.no_email_before
                && let Some(len) = self.email(at, text)
            {
                return Some(at + len);
            }
        }
        file_uri(text).map(|len| at + len)
    }

    fn url(&mut self, at: usize, text: &str) -> Option<usize> {
        let word = word_len(text);
        let prefix = if text.starts_with("www.") {
            4
        } else if text[word..].starts_with("://") {
            word + 3
        } else {
            return None;
        };
        let domain = domain(&text[prefix..])?;
        let host = &text[prefix..prefix + domain.end];
        if host.rsplit('.').take(2).any(|label| label.contains('_')) {
            // The same labels end every shorter host up to the last label.
            self.no_url_before = (at + prefix + domain.last_label).saturating_sub(4);
            return None;
        }
        let len = text
            .find(|c: char| c.is_whitespace() || c == '<')
            .unwrap_or(text.len());
        trim_url(&text[..len])
    }

    fn email(&mut self, at: usize, text: &str) -> Option<usize> {
        let name_len = |text: &str| text.find(|c| !is_email_char(c)).unwrap_or(text.len());
        let run = name_len(text);
        let scheme = if text.starts_with("mailto:") { 7 } else { 0 };
        let name = name_len(&text[scheme..]);
        let host_start = scheme + name + 1;
        if name > 0
            && text[scheme + name..].starts_with('@')
            && let Some(domain) = domain(&text[host_start..])
            && domain.last_label > 0
        {
            let mut address = &text[..host_start + domain.end];
            loop {
                if let Some(rest) = address
                    .strip_suffix('.')
                    .or_else(|| address.strip_suffix("__"))
                {
                    address = rest;
                } else if address.ends_with(['-', '_']) {
                    break;
                } else if address.len() > host_start {
                    return Some(address.len());
                } else {
                    break;
                }
            }
        }
        // Every start within the run fails alike, except one that makes its
        // end the `mailto:` scheme.
        let scheme_start = text[..run]
            .strip_suffix("mailto")
            .filter(|before| !before.is_empty() && text[run..].starts_with(':'))
            .map_or(run, str::len);
        self.no_email_before = at + scheme_start;
        None
    }
}

/// Whether `text` starts with `delimiter`, not followed by the delimiter's
/// character once more.
fn opens(text: &[u8], delimiter: &[u8]) -> bool {
    text.starts_with(delimiter) && text.get(delimiter.len()) != Some(&delimiter[0])
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_email_char(c: char) -> bool {
    is_word(c) || matches!(c, '.' | '-' | '+')
}

fn word_len(text: &str) -> usize {
    text.find(|c| !is_word(c)).unwrap_or(text.len())
}

struct Domain {
    end: usize,
    /// Where the last label starts.
    last_label: usize,
}

/// The dot-separated labels at the start of `text`.
fn domain(text: &str) -> Option<Domain> {
    let mut found = None;
    let mut start = 0;
    loop {
        let label = &text[start..];
        let len = label
            .find(|c| !(is_word(c) || c == '-'))
            .unwrap_or(label.len());
        if len == 0 {
            return found;
        }
        let end = start + len;
        found = Some(Domain {
            end,
            last_label: start,
        });
        if !text[end..].starts_with('.') {
            return found;
        }
        start = end + 1;
    }
}

fn file_uri(text: &str) -> Option<usize> {
    let path = text.strip_prefix("file:/")?;
    let len = path
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>' | '\''))
        .unwrap_or(path.len());
    if len == 0 {
        return None;
    }
    trim_url(&text[..text.len() - path.len() + len])
}

/// The length of `url` without punctuation that likely isn't part of it:
/// closing parentheses it doesn't open, HTML entities, and
/// [`TRAILING_PUNCTUATION`].
fn trim_url(url: &str) -> Option<usize> {
    let mut url = url;
    let opened = url.matches('(').count();
    let mut closed = url.matches(')').count();
    loop {
        let last = url.chars().next_back()?;
        let mut len = url.len() - last.len_utf8();
        if last == ')' && closed > opened {
            closed -= 1;
        } else if last == ';' {
            let before = &url[..len];
            let name = before.trim_end_matches(is_word);
            if name.len() < len && name.ends_with('&') {
                len = name.len() - 1;
            }
        } else if !TRAILING_PUNCTUATION.contains(&last) {
            return Some(url.len());
        }
        url = &url[..len];
    }
}

/// Whether Zim links `text` as a whole when it appears bare in a page.
pub fn is_url_link(text: &str) -> bool {
    let region = 0..text.len();
    text.chars()
        .next()
        .and_then(|c| Scanner::new(text).autolink(0, c, &region))
        == Some(text.len())
}
