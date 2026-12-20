//! Tests for the start screen's info column width and for gradient colors
//! past the last wordmark column.

use super::{END, GAP, HINT, gradient_color, lines};
use crate::cli::wordmark::{INDENT, ROWS, WIDTH};
use ratatui::style::Color;
use ratatui::text::Line;
use unicode_width::UnicodeWidthStr;

fn text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

#[test]
fn at_the_narrowest_width_with_info_a_long_workspace_is_cut_to_the_info_column() {
    // The info column starts after the indent, the wordmark and the gap; at
    // the narrowest width that shows it, it is exactly as wide as the hint.
    let width = INDENT.len() + WIDTH + GAP + HINT.width();
    let workspace = "/srv/projects/a-very-long-directory-name/sample";
    let rows = lines(workspace, None, width);

    // 26 columns: `…` and the last 25 characters of the path.
    let expected = format!(
        "{INDENT}{}{}…ong-directory-name/sample",
        ROWS[2],
        " ".repeat(GAP)
    );
    assert_eq!(text(&rows[2]), expected);
    assert_eq!(text(&rows[2]).width(), width);
    assert_eq!(
        text(&rows[3]),
        format!("{INDENT}{}{}{HINT}", ROWS[3], " ".repeat(GAP))
    );
}

#[test]
fn columns_past_the_last_wordmark_column_keep_the_end_color() {
    let end = Color::Rgb(END.0, END.1, END.2);
    assert_eq!(gradient_color(WIDTH - 1), end);
    assert_eq!(gradient_color(WIDTH), end);
    assert_eq!(gradient_color(WIDTH + 10), end);
}
