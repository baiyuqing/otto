//! The transcript gutter: one marker column per entry kind, kept on every row.
//!
//! The transcript used to hand whole entries to `Paragraph::wrap` with the
//! marker baked into the first line's text, so a prompt wider than the
//! terminal lost its marker on every row after the first and a reply carried
//! no marker at all. At a glance a turn boundary was invisible. This module
//! wraps styled lines by display column here instead, so the renderer can put
//! a marker on the first row and an aligned indent on the rest; the transcript
//! `Paragraph` then draws pre-wrapped lines with wrapping turned off.
//!
//! Markers are all East Asian width Neutral, never Ambiguous, so a terminal
//! configured to render ambiguous-width characters double still aligns them
//! at one column.
//!
//! A block may also be padded out to the full width with [`pad_rows`], which
//! is what turns an entry style's background colour into a band the eye can
//! find: a background paints only the cells its span covers, so an unpadded
//! row stops colouring where its text ends.
//!
//! [`strip_gutters`] is the inverse for clipboard copy: a drag selects
//! rendered rows, and pasting the markers back is never what the reader meant.

use crate::cli::repl::USER_MARK;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Assistant text, and the header line of a tool call.
pub(crate) const BULLET_MARK: &str = "⏺ ";
/// Compaction checkpoints, notifications, and other system entries.
pub(crate) const SYSTEM_MARK: &str = "✻ ";
/// A tool call's result, indented under its header.
pub(crate) const RESULT_MARK: &str = "  ⎿ ";

/// Every marker a rendered row can start with, longest first so
/// [`strip_gutters`] removes `"  ⎿ "` before it would match its own indent.
const MARKS: [&str; 4] = [RESULT_MARK, USER_MARK, BULLET_MARK, SYSTEM_MARK];

/// The indent that continues `mark` on the rows after the first: as many
/// spaces as the marker takes columns, so wrapped text stays in one block.
pub(crate) fn continuation(mark: &str) -> String {
    " ".repeat(mark.width())
}

/// Splits `spans` into rows at most `width` display columns wide.
///
/// Breaking is by display column (a CJK character counts as two), at the last
/// break opportunity on the row: after a space, or after a wide character,
/// which is where CJK text may break with no space to go by. A token longer
/// than the whole row has no opportunity in it and is cut where it overflows,
/// so a long path or hash still renders instead of disappearing. The space a
/// row breaks at is dropped rather than left dangling at the edge.
///
/// Styles are preserved across a break: a span cut in half becomes two spans
/// with the same style, and neighbouring characters that share a style are
/// coalesced back into one span. An empty input is one empty row, so a blank
/// markdown line keeps its blank row.
pub(crate) fn wrap_spans(spans: &[Span<'static>], width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let chars: Vec<(char, Style)> = spans
        .iter()
        .flat_map(|span| span.content.chars().map(|ch| (ch, span.style)))
        .collect();

    let mut rows: Vec<Vec<(char, Style)>> = Vec::new();
    let mut row: Vec<(char, Style)> = Vec::new();
    let mut column = 0usize;
    // Where on `row` a break may happen, if anywhere.
    let mut opportunity: Option<usize> = None;

    for (ch, style) in chars {
        let ch_width = ch.width().unwrap_or(0);
        if column + ch_width > width && !row.is_empty() {
            let cut = opportunity.filter(|&at| at > 0).unwrap_or(row.len());
            let rest = row.split_off(cut);
            while row.last().is_some_and(|(ch, _)| *ch == ' ') {
                row.pop();
            }
            rows.push(std::mem::take(&mut row));
            row = rest;
            column = row
                .iter()
                .map(|(ch, _)| ch.width().unwrap_or(0))
                .sum::<usize>();
            opportunity = None;
        }
        row.push((ch, style));
        column += ch_width;
        if ch == ' ' || ch_width == 2 {
            opportunity = Some(row.len());
        }
    }
    rows.push(row);
    rows.into_iter().map(coalesce).collect()
}

/// Rebuilds one row's characters into as few spans as their styles allow.
fn coalesce(row: Vec<(char, Style)>) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut current: Option<Style> = None;
    for (ch, style) in row {
        if current != Some(style) {
            if let Some(previous) = current {
                spans.push(Span::styled(std::mem::take(&mut text), previous));
            }
            current = Some(style);
        }
        text.push(ch);
    }
    if let Some(style) = current {
        spans.push(Span::styled(text, style));
    }
    spans
}

/// Wraps a whole block of lines to `width` columns under one gutter: `mark`
/// on the block's first row, its [`continuation`] indent on every row after
/// it, all in `style`.
///
/// One marker per block, not per line, is what makes a prompt or a reply read
/// as a single unit: a wrap or a paragraph break inside it keeps the aligned
/// indent instead of starting what looks like a new turn.
///
/// `width` is the whole column budget including the marker, so the text is
/// wrapped to what is left over. A width narrower than the marker leaves at
/// least one column for text rather than returning nothing.
pub(crate) fn block(
    lines: &[Line<'static>],
    mark: &str,
    style: Style,
    width: usize,
) -> Vec<Line<'static>> {
    let indent = continuation(mark);
    let text_width = width.saturating_sub(mark.width()).max(1);
    let mut out: Vec<Line<'static>> = Vec::new();
    for line in lines {
        for mut spans in wrap_spans(&line.spans, text_width) {
            let prefix = if out.is_empty() {
                mark
            } else {
                indent.as_str()
            };
            let mut row = vec![Span::styled(prefix.to_string(), style)];
            row.append(&mut spans);
            out.push(Line::from(row));
        }
    }
    out
}

/// Pads every row out to `width` display columns in `style`.
///
/// Only a padded row carries its entry's background colour to the edge of
/// the transcript; a row left at its text width paints a ragged stub instead
/// of a band, and the ragged right edge is exactly what makes a turn
/// boundary hard to find. A row already at or past `width` is left alone,
/// and the padding is dropped again on copy (rows are trimmed before
/// [`strip_gutters`] runs).
pub(crate) fn pad_rows(
    lines: Vec<Line<'static>>,
    style: Style,
    width: usize,
) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .map(|mut line| {
            let used: usize = line.spans.iter().map(|span| span.content.width()).sum();
            if let Some(missing) = width.checked_sub(used).filter(|missing| *missing > 0) {
                line.spans.push(Span::styled(" ".repeat(missing), style));
            }
            line
        })
        .collect()
}

/// Removes the rendered gutter from copied text.
///
/// The rows without a marker are continuations, so they lose the indent they
/// all share (`dedent`, the minimum leading-space count of the non-blank
/// ones). Dedenting by the shared minimum rather than by a fixed width is what
/// keeps a fenced code block's own indentation intact: only the columns the
/// gutter added come off, never a level of indentation the text itself
/// carried.
///
/// A row that starts with a marker loses the marker. Its text starts at the
/// gutter column, so any indent the text itself added on the shared rows (for
/// example the two-column code indent) is also present on it, measured after
/// the marker. It therefore also loses `dedent - marker width` leading spaces
/// when that is positive and the row has that many. For ordinary text the
/// shared indent equals the marker width and nothing more is removed.
pub(crate) fn strip_gutters(text: &str) -> String {
    let rows: Vec<(Option<usize>, &str)> = text
        .lines()
        .map(|line| {
            MARKS
                .iter()
                .find_map(|mark| {
                    line.strip_prefix(mark)
                        .map(|rest| (Some(mark.width()), rest))
                })
                .unwrap_or((None, line))
        })
        .collect();
    let leading = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let dedent = rows
        .iter()
        .filter(|(mark, line)| mark.is_none() && !line.trim().is_empty())
        .map(|(_, line)| leading(line))
        .min()
        .unwrap_or(0);
    rows.iter()
        .map(|(mark, line)| {
            if line.trim().is_empty() {
                ""
            } else if let Some(mark_width) = mark {
                &line[dedent.saturating_sub(*mark_width).min(leading(line))..]
            } else {
                &line[dedent.min(line.len())..]
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::{Color, Modifier};

    fn text(row: &[Span<'static>]) -> String {
        row.iter().map(|span| span.content.as_ref()).collect()
    }

    fn line_text(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    fn plain(value: &str) -> Line<'static> {
        Line::from(vec![Span::raw(value.to_string())])
    }

    #[test]
    fn every_marker_is_one_column_per_character() {
        for mark in MARKS {
            assert_eq!(
                mark.width(),
                mark.chars().count(),
                "{mark:?} must not be a wide or ambiguous glyph"
            );
        }
    }

    #[test]
    fn wrapping_breaks_at_the_column_budget() {
        let rows = wrap_spans(&[Span::raw("abcdefgh".to_string())], 3);
        let rows: Vec<String> = rows.iter().map(|row| text(row)).collect();
        assert_eq!(rows, ["abc", "def", "gh"]);
    }

    #[test]
    fn wrapping_breaks_at_a_word_boundary_and_drops_that_space() {
        let rows = wrap_spans(&[Span::raw("alpha bravo charlie".to_string())], 12);
        let rows: Vec<String> = rows.iter().map(|row| text(row)).collect();
        assert_eq!(rows, ["alpha bravo", "charlie"]);
    }

    #[test]
    fn wrapping_hard_breaks_a_token_wider_than_the_row() {
        let rows = wrap_spans(&[Span::raw("alpha abcdefghijkl".to_string())], 6);
        let rows: Vec<String> = rows.iter().map(|row| text(row)).collect();
        assert_eq!(rows, ["alpha", "abcdef", "ghijkl"]);
    }

    #[test]
    fn wrapping_counts_a_wide_character_as_two_columns() {
        let rows = wrap_spans(&[Span::raw("集群数量".to_string())], 5);
        let rows: Vec<String> = rows.iter().map(|row| text(row)).collect();
        assert_eq!(rows, ["集群", "数量"]);
    }

    #[test]
    fn wrapping_preserves_the_style_of_a_span_it_cuts() {
        let style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let rows = wrap_spans(&[Span::styled("abcd".to_string(), style)], 2);
        assert_eq!(rows.len(), 2);
        for row in &rows {
            assert_eq!(row[0].style, style);
        }
    }

    #[test]
    fn an_empty_line_stays_one_empty_row() {
        assert_eq!(wrap_spans(&[], 10).len(), 1);
        assert_eq!(wrap_spans(&[Span::raw(String::new())], 10).len(), 1);
    }

    #[test]
    fn the_marker_is_on_the_first_row_and_an_indent_on_the_rest() {
        let lines = block(
            &[plain("abcdefgh"), plain("ij")],
            BULLET_MARK,
            Style::default(),
            5,
        );
        let rendered: Vec<String> = lines.iter().map(line_text).collect();
        assert_eq!(
            rendered,
            ["⏺ abc", "  def", "  gh", "  ij"],
            "one marker per block, including explicit line breaks"
        );
    }

    #[test]
    fn the_marker_carries_the_entry_style() {
        let style = Style::default().fg(Color::Green);
        let lines = block(&[plain("hi")], USER_MARK, style, 20);
        assert_eq!(lines[0].spans[0].style, style);
    }

    #[test]
    fn a_width_narrower_than_the_marker_still_renders_a_column_of_text() {
        let lines = block(&[plain("ab")], RESULT_MARK, Style::default(), 2);
        let rendered: Vec<String> = lines.iter().map(line_text).collect();
        assert_eq!(rendered, ["  ⎿ a", "    b"]);
    }

    #[test]
    fn copying_drops_markers_and_the_gutter_indent() {
        let copied = strip_gutters("❯ what does this do\n⏺ it guards the query\n  from a timeout");
        assert_eq!(
            copied,
            "what does this do\nit guards the query\nfrom a timeout"
        );
    }

    #[test]
    fn copying_keeps_indentation_the_text_itself_carried() {
        let copied = strip_gutters("⏺ fn main() {\n      let x = 1;\n  }");
        assert_eq!(copied, "fn main() {\n    let x = 1;\n}");
    }

    #[test]
    fn copying_drops_a_result_marker_before_its_own_indent() {
        let copied = strip_gutters("  ⎿ ok\n    +2 lines");
        assert_eq!(copied, "ok\n+2 lines");
    }

    #[test]
    fn copying_leaves_a_blank_row_blank() {
        assert_eq!(strip_gutters("⏺ one\n\n⏺ two"), "one\n\ntwo");
        assert_eq!(strip_gutters("⏺ hi\n  there"), "hi\nthere");
        assert_eq!(strip_gutters("⏺   code1\n    code2"), "code1\ncode2");
        // Only one unmarked row, so its whole indent is the shared minimum.
        assert_eq!(strip_gutters("⏺   a\n      b"), "a\nb");
    }

    #[test]
    fn the_prompt_marker_is_not_the_markdown_quote_marker() {
        assert!(
            !USER_MARK.starts_with('>'),
            "a prompt marker that is `>` reads as a quoted line in a reply"
        );
    }

    #[test]
    fn padding_fills_a_row_out_to_the_full_width() {
        let style = Style::default().bg(Color::DarkGray);
        let lines = pad_rows(block(&[plain("hi")], USER_MARK, style, 10), style, 10);
        assert_eq!(line_text(&lines[0]).width(), 10);
        let padding = lines[0].spans.last().expect("a padded row has spans");
        assert_eq!(padding.style.bg, Some(Color::DarkGray));
    }

    #[test]
    fn padding_counts_display_columns_not_characters() {
        let style = Style::default().bg(Color::DarkGray);
        let lines = pad_rows(block(&[plain("集群")], USER_MARK, style, 10), style, 10);
        assert_eq!(line_text(&lines[0]).width(), 10);
    }

    #[test]
    fn padding_leaves_a_row_that_already_fills_the_width() {
        let style = Style::default().bg(Color::DarkGray);
        let filled = block(&[plain("abcdefgh")], USER_MARK, style, 10);
        let padded = pad_rows(filled.clone(), style, 10);
        assert_eq!(padded[0].spans.len(), filled[0].spans.len());
        assert_eq!(line_text(&padded[0]).width(), 10);
    }
}

#[cfg(test)]
mod wrap_tests;
