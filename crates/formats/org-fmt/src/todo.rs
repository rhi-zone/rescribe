//! TODO keywords that a document defines below the headings that use them.

use crate::ast::{Block, Inline, OrgDoc, Span};
use crate::block::{TodoKeywords, split_title};

impl OrgDoc {
    /// Reread the start of every heading with all `#+TODO:` lines of the
    /// document, as Org does. The parsers only use the lines above a heading,
    /// because the event APIs have already reported it when a later one comes.
    pub fn resolve_todo_keywords(&mut self) {
        let mut todo = TodoKeywords::default();
        let mut is_late = false;
        let mut seen_heading = false;
        for block in &self.blocks {
            match block {
                Block::Heading { .. } => seen_heading = true,
                Block::Keyword { key, value, .. } => {
                    is_late |= todo.note(key, value) && seen_heading;
                }
                _ => {}
            }
        }
        if is_late {
            self.blocks.iter_mut().for_each(|b| reread(b, &todo));
        }
    }
}

fn reread(block: &mut Block, keywords: &TodoKeywords) {
    let Block::Heading {
        todo,
        priority,
        commented,
        inlines,
        ..
    } = block
    else {
        return;
    };
    if todo.as_deref().is_some_and(|word| keywords.contains(word)) {
        return;
    }
    // What was read as the start of the heading is text again, and the text is
    // split anew.
    let mut text = String::new();
    if let Some(word) = todo.take() {
        text.push_str(&word);
        text.push(' ');
    }
    if let Some(value) = priority.take() {
        text.push_str(&format!("[#{value}] "));
    }
    if std::mem::take(commented) {
        text.push_str("COMMENT ");
    }
    let mut end = None;
    if let Some(Inline::Text { text: title, span }) = inlines.first() {
        text.push_str(title);
        end = Some(span.end);
        inlines.remove(0);
    }
    let start = split_title(&text, keywords);
    *todo = start.todo.map(str::to_string);
    *priority = start.priority.map(str::to_string);
    *commented = start.commented;
    let rest = if inlines.is_empty() {
        start.rest.trim_end()
    } else {
        start.rest
    };
    if !rest.is_empty() {
        let span = end.map_or(Span::NONE, |end| {
            Span::new(end.saturating_sub(rest.len()), end)
        });
        let text = rest.to_string();
        inlines.insert(0, Inline::Text { text, span });
    }
}

#[cfg(test)]
mod tests {
    use crate::{Block, parse_str};

    #[test]
    fn later_keywords_apply_to_earlier_headings() {
        let input = "* WAIT [#A] x\n* TODO y *b*\n* z\n#+TODO: WAIT | GONE\n";
        let (mut doc, diagnostics) = parse_str(input);
        assert_eq!(diagnostics[0].code, "org::late-todo-keywords");
        doc.resolve_todo_keywords();
        let reference = parse_str(&format!("#+TODO: WAIT | GONE\n{input}")).0;
        assert_eq!(
            doc.strip_spans().blocks[..3],
            reference.strip_spans().blocks[1..4]
        );
        assert!(matches!(&doc.blocks[0], Block::Heading { inlines, .. }
            if input[inlines[0].span().start..inlines[0].span().end] == *"x"));
    }
}
