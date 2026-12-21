//! Only activate literal web addresses that match the displayed cells.
use ratatui::text::Line;
use unicode_width::UnicodeWidthStr;

fn address(text: &str) -> Option<&str> {
    let end = text
        .find(|c: char| c.is_whitespace() || "<>\"'`，。；！？、（）【】".contains(c))
        .unwrap_or(text.len());
    let mut candidate = text[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
    for (left, right) in [('(', ')'), ('[', ']'), ('{', '}')] {
        while candidate.ends_with(right)
            && candidate.matches(right).count() > candidate.matches(left).count()
        {
            candidate = &candidate[..candidate.len() - 1];
        }
    }
    let url = url::Url::parse(candidate).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && !candidate.contains('\\'))
    .then_some(candidate)
}

pub(super) fn target(
    lines: &[Line<'_>],
    row: usize,
    col: usize,
    width: usize,
    raw: &str,
) -> Option<String> {
    // Reassemble only full-width continuations within this entry. Never follow
    // a hidden Markdown destination or invent an address across a hard break.
    // Bound the work per mouse event, even on very long, unbroken messages.
    const MAX_WRAP_ROWS: usize = 128;
    let continues = |line: &Line<'_>| {
        line.width() == width && line.spans.last().is_some_and(|s| !s.content.ends_with(' '))
    };
    let mut first = row;
    while first > 0 && continues(&lines[first - 1]) && row - first < MAX_WRAP_ROWS {
        first -= 1;
    }
    let mut text = String::new();
    let mut hit = 0;
    for (index, line) in lines.iter().enumerate().skip(first) {
        let (prefix, body) = line.spans.split_first()?;
        if index == row {
            hit = text.width() + col.checked_sub(prefix.width())?;
            if col >= line.width() {
                return None;
            }
        }
        for span in body {
            text.push_str(&span.content);
        }
        if !continues(line) {
            break;
        }
        if index == row + MAX_WRAP_ROWS && index + 1 < lines.len() {
            return None;
        }
    }
    for (start, _) in text.match_indices("http") {
        if text[..start].ends_with(|c: char| c.is_ascii_alphanumeric() || "/@_".contains(c)) {
            continue;
        }
        let tail = &text[start..];
        if !tail.starts_with("https://") && !tail.starts_with("http://") {
            continue;
        }
        let Some(url) = address(tail) else {
            continue;
        };
        let x = text[..start].width();
        if (x..x + url.width()).contains(&hit) && raw.contains(url) {
            return Some(url.to_owned());
        }
    }
    None
}
