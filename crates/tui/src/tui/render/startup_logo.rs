//! The start screen: the `otto` wordmark with a color gradient and, when the
//! transcript is wide enough, the version, the workspace and a help hint.
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::cli::wordmark::{INDENT, ROWS, WIDTH};
use crate::tui::layout::escape_single_line_text;

/// Columns between the wordmark and the info column.
const GAP: usize = 4;
const HINT: &str = "? for help · /exit to quit";
/// Gradient stops at the first, middle and last wordmark column.
const START: (u8, u8, u8) = (45, 212, 191);
const MIDDLE: (u8, u8, u8) = (96, 165, 250);
const END: (u8, u8, u8) = (167, 139, 250);

/// Which parts of the start screen fit the transcript width.
enum Layout {
    WordmarkOnly,
    /// The info column is `width` columns wide.
    WithInfo {
        width: usize,
    },
}

fn layout(transcript_width: usize) -> Layout {
    let info_start = INDENT.len() + WIDTH + GAP;
    if info_start + HINT.width() <= transcript_width {
        Layout::WithInfo {
            width: transcript_width - info_start,
        }
    } else {
        Layout::WordmarkOnly
    }
}

/// The four start-screen rows for a transcript `width` columns wide.
/// `home` is the user's home directory, shown as `~` in the workspace path.
pub(super) fn lines(workspace: &str, home: Option<&str>, width: usize) -> Vec<Line<'static>> {
    // Info lines for wordmark rows 1..=3; wordmark row 0 has none.
    let info: Vec<Line<'static>> = match layout(width) {
        Layout::WordmarkOnly => Vec::new(),
        Layout::WithInfo { width } => {
            let dim = Style::default().fg(Color::DarkGray);
            vec![
                Line::from(vec![
                    Span::styled("otto", Style::default().add_modifier(Modifier::BOLD)),
                    Span::styled(format!("  {}", env!("CARGO_PKG_VERSION")), dim),
                ]),
                Line::from(Span::styled(
                    fit_left(&shorten_home(workspace, home), width),
                    dim,
                )),
                Line::from(Span::styled(HINT, dim)),
            ]
        }
    };
    ROWS.iter()
        .enumerate()
        .map(|(index, row)| {
            let mut spans = vec![Span::raw(INDENT)];
            spans.extend(wordmark_spans(row));
            if let Some(extra) = index.checked_sub(1).and_then(|i| info.get(i)) {
                spans.push(Span::raw(" ".repeat(GAP)));
                spans.extend(extra.spans.iter().cloned());
            }
            Line::from(spans)
        })
        .collect()
}

/// One span per non-space cell, colored by its column; runs of spaces stay
/// unstyled.
fn wordmark_spans(row: &str) -> Vec<Span<'static>> {
    row.chars()
        .enumerate()
        .map(|(column, cell)| {
            if cell == ' ' {
                Span::raw(" ")
            } else {
                Span::styled(
                    cell.to_string(),
                    Style::default().fg(gradient_color(column)),
                )
            }
        })
        .collect()
}

/// Linear gradient over the wordmark columns with stops at the first, the
/// middle and the last column; channels are rounded.
pub(super) fn gradient_color(column: usize) -> Color {
    let t = column.min(WIDTH - 1) as f64 / (WIDTH - 1) as f64;
    let (from, to, local) = if t <= 0.5 {
        (START, MIDDLE, t * 2.0)
    } else {
        (MIDDLE, END, (t - 0.5) * 2.0)
    };
    let channel = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * local).round() as u8;
    Color::Rgb(
        channel(from.0, to.0),
        channel(from.1, to.1),
        channel(from.2, to.2),
    )
}

/// Replaces the home directory prefix with `~` (only when the path is the
/// home directory or continues with `/`) and escapes control characters.
pub(super) fn shorten_home(workspace: &str, home: Option<&str>) -> String {
    let shown = match home.map(|home| home.trim_end_matches('/')) {
        Some(home) if !home.is_empty() => match workspace.strip_prefix(home) {
            Some("") => "~".to_string(),
            Some(rest) if rest.starts_with('/') => format!("~{rest}"),
            _ => workspace.to_string(),
        },
        _ => workspace.to_string(),
    };
    escape_single_line_text(&shown)
}

/// Cuts `text` from the left and prefixes `…` when it is wider than `width`
/// columns, so the end of the path stays visible.
pub(super) fn fit_left(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    let mut kept = 1; // columns of the `…` prefix
    let mut tail: Vec<char> = Vec::new();
    for ch in text.chars().rev() {
        let w = ch.width().unwrap_or(0);
        if kept + w > width {
            break;
        }
        kept += w;
        tail.push(ch);
    }
    tail.push('…');
    tail.iter().rev().collect()
}

#[cfg(test)]
mod info_column_tests;
