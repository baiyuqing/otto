//! Tests for where `wrap_spans` breaks a row: at the last space or after the
//! last wide character before the overflow, not at the overflow column.

use super::wrap_spans;
use ratatui::text::Span;

fn rows(text: &str, width: usize) -> Vec<String> {
    wrap_spans(&[Span::raw(text.to_string())], width)
        .iter()
        .map(|row| row.iter().map(|span| span.content.as_ref()).collect())
        .collect()
}

#[test]
fn a_row_breaks_at_the_last_space_before_the_overflowing_word() {
    // "alpha " takes six of the eight columns; "bravo" overflows at its third
    // character, so the row breaks after "alpha " and the space is dropped.
    assert_eq!(rows("alpha bravo", 8), ["alpha", "bravo"]);
    assert_eq!(rows("one two three", 9), ["one two", "three"]);
}

#[test]
fn a_row_breaks_after_a_wide_character_without_a_space() {
    // `集` takes two of the three columns; "abc" overflows at `b`, so the row
    // breaks after the wide character and "abc" moves to the next row whole.
    assert_eq!(rows("集abc", 3), ["集", "abc"]);
}
