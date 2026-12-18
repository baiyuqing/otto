//! Code-block layout for the transcript markdown renderer.
//!
//! The pinned `tui-markdown` renderer brackets a code block with an opening
//! line `{fence}{lang}` and a closing line `{fence}`, where `{fence}` comes from
//! `StyleSheet::code_block_fence`. This module makes the renderer emit a
//! sentinel as the fence ([`FENCE`]) and then rewrites the rendered lines:
//!
//! - the closing fence line is dropped,
//! - the opening fence line becomes a dimmed language label, or is dropped when
//!   the language is empty (indented code blocks have no language),
//! - quote markers `>` in the prefix of every output row (label, code, wrapped
//!   and empty rows) become the dim quote bar `│`, like ordinary quoted text,
//! - every non-empty code line gets a two-column indent after its list and
//!   quote prefix spans,
//! - code lines longer than the viewport are hard-wrapped by display column.
//!
//! The sentinel contains a control character. `markdown::sanitize_event`
//! escapes every control character in parser text, code and info strings
//! before rendering (`layout::escape_plain_text` and
//! `layout::escape_single_line_text` turn them into `\xNN`), so document
//! content can never contain [`FENCE`], and a line whose span starts with it is
//! always a fence line produced by the renderer. No sentinel survives
//! [`rewrite`].
//!
//! Why code rows are wrapped here and not by `gutter::wrap_spans`: that
//! function breaks at spaces and drops the space at the break, which would
//! delete characters from code. Every row produced here fits within `width`,
//! so the gutter wrapping leaves it unchanged. Why continuation rows repeat the
//! two-column indent: copying the transcript goes through
//! `gutter::strip_gutters`, which removes the shared minimum indent of the
//! rows that carry no marker. If continuation rows had no indent, that minimum
//! would be zero and the indent of the first rows would stay in the copied
//! text.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Fence text handed to `tui-markdown`. Starts and ends with U+0001, which the
/// event sanitizer escapes everywhere else.
pub(super) const FENCE: &str = "\u{1}otto-code\u{1}";

/// Columns of indentation added to every code row.
const INDENT: usize = 2;

/// Rewrites the lines rendered with [`FENCE`] fences. `width` is the text
/// width without the transcript gutter.
pub(super) fn rewrite(lines: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut in_code = false;
    let mut prefix_len = 0;
    for mut line in lines {
        if let Some(index) = line
            .spans
            .iter()
            .position(|span| span.content.starts_with(FENCE))
        {
            if in_code {
                in_code = false;
                continue;
            }
            in_code = true;
            // Spans before the fence span are the list and quote prefixes the
            // renderer spliced in (`prefix_spans` in tui-markdown).
            prefix_len = index;
            let label = line.spans[index].content[FENCE.len()..].trim().to_owned();
            if !label.is_empty() {
                line.spans.truncate(index);
                quote_bars(&mut line.spans);
                line.spans.push(Span::styled(
                    label,
                    Style::new().add_modifier(Modifier::DIM),
                ));
                // The label is not code: drop the code line style.
                line.style = Style::default();
                out.push(line);
            }
        } else if in_code {
            wrap_code_line(line, prefix_len, width, &mut out);
        } else {
            out.push(line);
        }
    }
    out
}

/// Replaces each quote marker span (`">"`, one per quote level, spliced in by
/// the renderer) in `prefix` with the quote bar `│` in the style the ordinary
/// quote bar ends up with: dim, default foreground. Only prefix spans are
/// passed here, so a literal `>` in code content is never touched.
fn quote_bars(prefix: &mut [Span<'static>]) {
    for span in prefix {
        if span.content == ">" {
            *span = Span::styled("│", Style::new().add_modifier(Modifier::DIM));
        }
    }
}

/// Indents one code line and splits it into rows of at most `width` columns.
/// Empty lines are kept as the renderer produced them.
fn wrap_code_line(
    line: Line<'static>,
    prefix_len: usize,
    width: usize,
    out: &mut Vec<Line<'static>>,
) {
    let prefix_len = prefix_len.min(line.spans.len());
    let prefix: Vec<Span<'static>> = line.spans[..prefix_len].to_vec();
    let content = &line.spans[prefix_len..];
    if content.iter().all(|span| span.content.is_empty()) {
        let mut line = line;
        quote_bars(&mut line.spans[..prefix_len]);
        line.style = Style::default();
        out.push(line);
        return;
    }
    let mut prefix = prefix;
    quote_bars(&mut prefix);
    let prefix_width: usize = prefix.iter().map(|span| span.content.width()).sum();
    let budget = width.saturating_sub(prefix_width + INDENT).max(1);

    let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut column = 0;
    for span in content {
        for ch in span.content.chars() {
            let ch_width = ch.width().unwrap_or(0);
            if column > 0 && column + ch_width > budget {
                rows.push(Vec::new());
                column = 0;
            }
            let row = rows.last_mut().expect("rows is never empty");
            match row.last_mut() {
                Some(last) if last.style == span.style => last.content.to_mut().push(ch),
                _ => row.push(Span::styled(ch.to_string(), span.style)),
            }
            column += ch_width;
        }
    }
    for row in rows {
        let mut spans = prefix.clone();
        spans.push(Span::raw(" ".repeat(INDENT)));
        // The row style moves onto the code spans so that the prefix spans
        // carry only their own style (the quote bar must not turn yellow).
        spans.extend(row.into_iter().map(|mut span| {
            span.style = line.style.patch(span.style);
            span
        }));
        out.push(Line {
            spans,
            style: Style::default(),
            alignment: line.alignment,
        });
    }
}
