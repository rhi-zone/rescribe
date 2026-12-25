//! Keeps `typst-syntax`'s recursive parser from overflowing the stack.
//!
//! How deep the parser recurses can't be read off the text without knowing
//! where code, markup and math begin and end, which takes a parser. But two
//! things hold:
//! - Each level of recursion consumes a token of a known set, so `n` such
//!   tokens can't take the parser more than `n` levels deeper.
//! - The tree of a prefix shows how many levels are open at its end: the
//!   nodes on the path to its last token.
//!
//! So [`safe_len`] parses the input in windows of as many of these tokens as
//! there are levels left. To not start over each time, it leaves out finished
//! parts of the loops that the parser is in, such as paragraphs, statements
//! and arguments, whose absence the parser can't notice.

use typst_syntax::{SyntaxKind, SyntaxNode, is_newline, link_prefix};

use crate::syntax::children;

/// Deepest nesting that is parsed. A level is a content block, a call, an
/// operand, a list item and so on, so `#f[` takes two. This is meant to stay well
/// below the 2 MiB of stack that Rust gives a thread; the parser's use per level
/// is an estimate from its source.
pub const MAX_NESTING: usize = 128;

/// Longest text kept to reproduce a column; see [`stand_in`].
const MAX_COLUMN: usize = 1 << 16;

const KEYWORDS: &[&str] = &[
    "and", "context", "else", "for", "if", "import", "in", "include", "let", "not", "or", "return",
    "set", "show", "while",
];

/// Whether a token that contains `c` can make the parser recurse, in any mode.
fn recurses(c: char, previous: Option<char>) -> bool {
    match c {
        '[' | '{' | '(' | '$' | '*' | '_' | '^' | '/' | '-' | '+' | '<' | '>' => true,
        // `==` doesn't associate, so a run of it stays at one level.
        '=' => previous != Some('='),
        // `1.` in an enumeration.
        '.' => previous.is_some_and(|p| p.is_ascii_digit()),
        // Blocks with the opening delimiters, roots and minus sign of math.
        '\u{2000}'..='\u{2FFF}' | '\u{3000}'..='\u{301F}' | '\u{FF00}'..='\u{FF65}' => true,
        _ => false,
    }
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t') || is_newline(c)
}

/// Whether text that comes before `next` can be cut off without a change to
/// how the tokens before the last one are read, or whether the last one opens
/// or closes something.
fn can_cut(before: &str, next: char) -> bool {
    match before.chars().next_back() {
        Some(',' | ';' | '"') => true,
        Some(c) if is_space(c) => !is_space(next),
        _ => before.ends_with("//") || before.ends_with("/*"),
    }
}

/// The number of recursing tokens that `text` may have.
fn cost(text: &str) -> usize {
    let mut previous = None;
    let symbols = text
        .chars()
        .filter(|&c| recurses(c, previous.replace(c)))
        .count();
    let words = text.split(|c: char| !c.is_ascii_alphabetic());
    symbols + words.filter(|w| KEYWORDS.contains(w)).count()
}

enum Window {
    /// The rest of the input fits.
    Rest,
    Cut(usize),
    /// There is no place to cut before the budget is used up.
    Full,
}

/// The longest window from `from` on with at most `budget` recursing tokens.
fn window(input: &str, from: usize, budget: usize) -> Window {
    let mut cost = 0;
    let mut cut = None;
    let mut word = from;
    let mut previous = None;
    let mut dashes = 0;
    for (i, c) in input[from..].char_indices() {
        let at = from + i;
        // In markup, dashes are read in threes.
        let between_dashes = c == '-' && dashes > 0 && dashes % 3 == 0;
        if at > from && (between_dashes || can_cut(&input[from..at], c)) {
            cut = Some(at);
        }
        dashes = if c == '-' { dashes + 1 } else { 0 };
        if !c.is_ascii_alphabetic() {
            cost += usize::from(KEYWORDS.contains(&&input[word..at]));
            word = at + c.len_utf8();
        }
        cost += usize::from(recurses(c, previous));
        if cost > budget {
            return cut.map_or(Window::Full, Window::Cut);
        }
        previous = Some(c);
    }
    Window::Rest
}

/// The end of the comment, raw text, string or bare link that `text` starts
/// with, if it ends. Mirrors the lexer.
fn token_end(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        return text.find(is_newline);
    }
    if let Some(rest) = text.strip_prefix("/*") {
        let mut depth = 1;
        let mut state = '_';
        for (i, c) in rest.char_indices() {
            state = match (state, c) {
                ('*', '/') => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(2 + i + 1);
                    }
                    '_'
                }
                ('/', '*') => {
                    depth += 1;
                    '_'
                }
                _ => c,
            };
        }
        return None;
    }
    if let Some(rest) = text.strip_prefix('"') {
        let mut escaped = false;
        for (i, c) in rest.char_indices() {
            match c {
                '"' if !escaped => return Some(1 + i + 1),
                '\\' => escaped = !escaped,
                _ => escaped = false,
            }
        }
        return None;
    }
    if let Some((scheme, rest)) = text.split_once("://")
        && matches!(scheme, "http" | "https")
    {
        return Some(scheme.len() + "://".len() + link_prefix(rest).0.len());
    }
    let fence = text.len() - text.trim_start_matches('`').len();
    if fence == 2 {
        return Some(2);
    }
    let mut found = 0;
    for (i, c) in text[fence..].char_indices() {
        found = if c == '`' { found + 1 } else { 0 };
        if found == fence {
            return Some(fence + i + 1);
        }
    }
    None
}

/// Whether a leaf at the end of a prefix is a token that goes on after it, in
/// which nothing is recursed into.
fn is_unfinished(leaf: &SyntaxNode) -> bool {
    let text = leaf.text().as_str();
    match leaf.kind() {
        SyntaxKind::Link => return true,
        SyntaxKind::LineComment | SyntaxKind::BlockComment => {}
        SyntaxKind::Error if text.starts_with(['"', '`']) => {}
        _ => return false,
    }
    token_end(text).is_none()
}

/// What to keep of a prefix that was parsed.
struct Prefix {
    /// Text after which the parser is in the same state.
    context: String,
    /// Levels open at the end.
    depth: usize,
    /// Offset at which nothing was open.
    boundary: Option<usize>,
    /// Length of the unfinished token at the end.
    unfinished: Option<usize>,
}

/// What to write for `left_out` so that the column of what follows stays the
/// same, as it decides which lines belong to a list item. This is `lead` and a
/// comment. `None` if there is no room for that.
///
/// Columns over [`MAX_COLUMN`] are read as that, which only matters to a list
/// item starting there with a line below it that is indented as far.
fn stand_in(left_out: &str, lead: &str) -> Option<String> {
    let line = left_out.rfind(is_newline).map(|i| &left_out[i..]);
    let column = match line {
        Some(line) => line.chars().count() - 1,
        None => left_out.chars().count(),
    };
    if line.is_some() || column > MAX_COLUMN {
        let spaces = column.min(MAX_COLUMN).checked_sub(2)?;
        return Some(format!("{lead}/*\n{}*/", " ".repeat(spaces)));
    }
    let missing = column.checked_sub(lead.len())?;
    match missing {
        0 => Some(lead.to_owned()),
        1..=3 if !lead.is_empty() => Some(format!("{lead}{}", ",".repeat(missing))),
        1..=3 => None,
        _ => Some(format!("{lead}/*{}*/", " ".repeat(missing - 4))),
    }
}

/// Which part of `node`, whose last child that isn't trivia is `last`, can be
/// left out: up to which offset, and what takes its place.
fn finished(
    text: &str,
    kids: &[(&SyntaxNode, usize)],
    last: usize,
    kind: SyntaxKind,
    parent: Option<SyntaxKind>,
) -> Option<(std::ops::Range<usize>, String)> {
    let end = |i: usize| kids[i].1 + kids[i].0.len();
    let position = |upto: usize, kind| kids[..upto].iter().rposition(|(c, _)| c.kind() == kind);
    let first = kids.first()?.1;
    match kind {
        SyntaxKind::Markup => {
            let count = if kids[last].0.kind() == SyntaxKind::Text {
                last + 1
            } else {
                kids[..last]
                    .iter()
                    .rposition(|(c, _)| {
                        matches!(c.kind(), SyntaxKind::Space | SyntaxKind::Parbreak)
                    })
                    .filter(|&i| i > 0)?
            };
            // Brackets that are text have to be balanced before `]` can close
            // a content block.
            let mut open = 0usize;
            for (c, _) in &kids[..count] {
                match c.text().as_str() {
                    "[" if c.kind() == SyntaxKind::Text => open += 1,
                    "]" if c.kind() == SyntaxKind::Text => open = open.saturating_sub(1),
                    _ => {}
                }
            }
            // The comma keeps what follows from being at the start of a line.
            let range = first..end(count - 1);
            let lead = format!("{},", "[".repeat(open));
            let instead = stand_in(&text[range.clone()], &lead)?;
            Some((range, instead))
        }
        SyntaxKind::Math if parent == Some(SyntaxKind::Equation) => {
            let space = position(last, SyntaxKind::Space).filter(|&i| i > 0)?;
            let range = first..kids[space].1;
            let instead = stand_in(&text[range.clone()], ",")?;
            Some((range, instead))
        }
        SyntaxKind::Code => {
            let semicolon = position(last + 1, SyntaxKind::Semicolon).map(end);
            let newline = kids[..last]
                .iter()
                .rposition(|(c, _)| c.kind() == SyntaxKind::Space && c.text().contains(is_newline))
                .map(|i| kids[i].1);
            let range = first..semicolon.max(newline)?;
            let instead = stand_in(&text[range.clone()], "")?;
            Some((range, instead))
        }
        SyntaxKind::Args => {
            let open = kids.iter().position(|(c, _)| c.text() == "(")?;
            let comma = position(last + 1, SyntaxKind::Comma).filter(|&i| i > open)?;
            let range = end(open)..end(comma);
            let instead = stand_in(&text[range.clone()], "")?;
            Some((range, instead))
        }
        _ => None,
    }
}

fn prefix(text: &str) -> Prefix {
    let root = typst_syntax::parse(text);
    let mut out = Prefix {
        context: String::new(),
        depth: 0,
        boundary: None,
        unfinished: None,
    };

    let mut leaf = &root;
    while let Some(child) = leaf.children().rfind(|c| !c.is_empty()) {
        leaf = child;
    }
    if is_unfinished(leaf) {
        out.unfinished = Some(leaf.len());
    }

    let mut copied = 0;
    let (mut node, mut start, mut parent) = (&root, 0, None);
    loop {
        let kids: Vec<_> = children(node, start).collect();
        let Some(last) = kids
            .iter()
            .rposition(|(c, _)| !c.is_empty() && !c.kind().is_trivia())
        else {
            break;
        };
        if let Some((range, instead)) = finished(text, &kids, last, node.kind(), parent) {
            out.context.push_str(&text[copied..range.start]);
            out.context.push_str(&instead);
            copied = range.end;
            if parent.is_none() {
                // Whitespace that follows can go with what is before it.
                let rest = &text[range.end..];
                out.boundary = Some(text.len() - rest.trim_start_matches(is_space).len());
            }
        }
        let (child, at) = kids[last];
        if child.children().len() == 0 {
            // An error may have replaced nodes by their text.
            if child.kind() == SyntaxKind::Error && !is_unfinished(child) {
                out.depth += cost(child.text());
            }
            break;
        }
        // These always come with their parent.
        if !matches!(
            child.kind(),
            SyntaxKind::Markup | SyntaxKind::Args | SyntaxKind::Code
        ) {
            out.depth += 1;
        }
        parent = Some(node.kind());
        (node, start) = (child, at);
    }
    out.context.push_str(&text[copied..]);
    out
}

/// The length of the longest prefix of `input` that is known to be nested at
/// most [`MAX_NESTING`] levels deep and that ends outside of any construct,
/// or all of `input`.
pub(crate) fn safe_len(input: &str) -> usize {
    let mut context = String::new();
    let mut depth = 0;
    let mut boundary = 0;
    let mut cut = 0;
    // Where the token at `cut` ends.
    let mut resume = 0;
    loop {
        let next = match window(input, resume, MAX_NESTING.saturating_sub(depth)) {
            Window::Rest => return input.len(),
            Window::Cut(next) => next,
            Window::Full => {
                // Nothing is open if text would end up at the top.
                context.push('x');
                let root = typst_syntax::parse(&context);
                let last = root.children().rfind(|c| !c.is_empty());
                let outside = last.is_some_and(|c| c.kind() == SyntaxKind::Text);
                return if outside { cut } else { boundary };
            }
        };
        let known = context.len();
        context.push_str(&input[cut..next]);
        let parsed = prefix(&context);
        // Anything before `known` may stand for more than itself.
        if let Some(at) = parsed.boundary
            && at >= known
        {
            boundary = next - (context.len() - at);
        }
        depth = parsed.depth;
        cut = next;
        resume = match parsed.unfinished {
            Some(len) => {
                let start = cut - len;
                start + token_end(&input[start..]).unwrap_or(input.len() - start)
            }
            None => cut,
        };
        context = parsed.context;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_input_is_not_deep() {
        let units = [
            "Some *strong*, _emph_ and `raw` text [0, 1) with $x_1 + (a)/b$ - see @ref.\n\n",
            "- a\n  - b\n    + c #f(1, [x])[y]\n",
            "#let x(a, b) = { let y = (1, 2); if a { b } else { y } }\n",
            "#table(columns: 2, [a], [*b*], table.cell(colspan: 2)[c])\n",
            "```c\nint f(int *a) { return a[0]; }\n```\n// --- [ ( {\n/* ((( */ \"(((\" ",
            "a[b] ",
            "*a* ",
            "$a_1^2$ ",
        ];
        for unit in units {
            for (open, close) in [("", ""), ("#[", "]"), ("#f(a, [", "], b)")] {
                let input = format!("{open}{}{close}\n", unit.repeat(300));
                assert_eq!(safe_len(&input), input.len(), "{open}{unit}{close}");
            }
        }
        for (open, unit, close) in [
            ("#f(", "[a], -1, ", ")"),
            ("#f(", "[a],-1,", ")"),
            ("#{\n", "let x = -1\n", "}"),
            ("#{", "let x = -1;", "}"),
            ("$ ", "x_1 + y^2 ", " $"),
            ("```\n", "((( [[[ - - -\n", "```"),
            ("#f(\"", "(((((-----", "\")"),
            ("//", "-----", ""),
            ("/*", "-----", "*/"),
            ("- a\n", "  - b\n", ""),
            ("https://a.b/", "a-b_c/", ""),
            ("", "-----", ""),
            ("", "=====", ""),
        ] {
            let input = format!("Text\n{open}{}{close}\n\nEnd\n", unit.repeat(300));
            assert_eq!(safe_len(&input), input.len(), "{open}{unit}{close}");
        }
    }

    #[test]
    fn deep_input_ends_at_a_boundary() {
        for unit in [
            "#[", "#emph[", "- ", "#(", "*_", "+ ", "/ a: ", "1. ", "[#", "$", "#{", "{",
        ] {
            let input = format!("One *two*\n\n{}", unit.repeat(3000));
            assert_eq!(safe_len(&input), "One *two*\n\n".len(), "{unit}");
        }
        for (open, unit) in [
            ("#", "if "),
            ("#", "while "),
            ("#", "import "),
            ("#", "include "),
            ("#", "return "),
            ("#", "context "),
            ("#", "show "),
            ("#", "show: "),
            ("#", "let x = "),
            ("#", "for x in "),
            ("#", "if a {} else "),
            ("#(", "not "),
            ("#(", "- "),
            ("#(", "x => "),
            ("#(", "x = "),
            ("#(", "f("),
            ("#let (", "..a, ("),
            ("$", "("),
            ("$", "a^"),
            ("$", "a_"),
            ("$", "√"),
            ("$", "f("),
            ("$", "#f("),
        ] {
            let input = format!("One\n\n{open}{}", unit.repeat(3000));
            assert_eq!(safe_len(&input), "One\n\n".len(), "{open}{unit}");
        }
    }
}
