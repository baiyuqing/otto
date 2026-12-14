//! CJK punctuation compatibility for leftover literal strong delimiters only.
//! Runs stop at every parser boundary, so code, links, escapes, entities and
//! table cells retain their parser meaning. This is not a Markdown renderer.

use std::ops::Range;

use pulldown_cmark::{Event, Tag, TagEnd};

pub(super) fn events<'a>(
    source: &str,
    parser: impl Iterator<Item = (Event<'a>, Range<usize>)>,
) -> Vec<Event<'a>> {
    let mut output = Vec::new();
    let mut run = Vec::new();
    let mut excluded = 0usize;
    for (event, range) in parser {
        match event {
            Event::Text(text) if excluded == 0 => {
                let escaped = source.as_bytes()[..range.start]
                    .iter()
                    .rev()
                    .take_while(|&&byte| byte == b'\\')
                    .count()
                    % 2
                    == 1;
                let literal = source
                    .get(range)
                    .is_some_and(|slice| slice == text.as_ref())
                    && !escaped;
                run.push((text.to_string(), literal));
            }
            other => {
                flush(&mut run, &mut output);
                match &other {
                    Event::Start(
                        Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. } | Tag::Table(_),
                    ) => excluded += 1,
                    Event::End(
                        TagEnd::CodeBlock | TagEnd::Link | TagEnd::Image | TagEnd::Table,
                    ) => excluded -= 1,
                    _ => {}
                }
                output.push(other);
            }
        }
    }
    flush(&mut run, &mut output);
    output
}

fn flush(run: &mut Vec<(String, bool)>, output: &mut Vec<Event<'_>>) {
    let mut joined = String::new();
    let mut literal = Vec::new();
    for (text, allowed) in run.drain(..) {
        joined.push_str(&text);
        literal.resize(joined.len(), allowed);
    }
    let mut delimiters = Vec::new();
    let mut from = 0;
    while let Some(found) = joined[from..].find("**") {
        let at = from + found;
        if literal[at] && literal[at + 1] {
            delimiters.push(at);
        }
        from = at + 2;
    }
    let mut open = None;
    let mut position = 0;
    for at in delimiters {
        match open {
            None if joined[at + 2..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace()) =>
            {
                open = Some(at)
            }
            Some(start)
                if at > start + 2
                    && joined[..at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| !c.is_whitespace()) =>
            {
                if start > position {
                    output.push(Event::Text(joined[position..start].to_owned().into()));
                }
                output.push(Event::Start(Tag::Strong));
                output.push(Event::Text(joined[start + 2..at].to_owned().into()));
                output.push(Event::End(TagEnd::Strong));
                position = at + 2;
                open = None;
            }
            _ => {}
        }
    }
    if position < joined.len() {
        output.push(Event::Text(joined[position..].to_owned().into()));
    }
}
