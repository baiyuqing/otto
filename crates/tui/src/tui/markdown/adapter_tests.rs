//! Tests for the adapter around `tui-markdown`: link and autolink styles,
//! quote bars after a list indent, CJK strong delimiters next to entities,
//! links and code blocks, and code-row wrapping at the column budget.

use super::render;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Text;

fn spans(text: &Text<'_>) -> Vec<Vec<(String, Style)>> {
    text.lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| (span.content.to_string(), span.style))
                .collect()
        })
        .collect()
}

fn rows(text: &Text<'_>) -> Vec<String> {
    text.lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

fn bold_pieces(text: &Text<'_>) -> Vec<String> {
    text.lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter(|span| span.style.add_modifier.contains(Modifier::BOLD))
        .map(|span| span.content.to_string())
        .collect()
}

fn piece(text: &str, style: Style) -> (String, Style) {
    (text.to_string(), style)
}

fn link() -> Style {
    Style::new()
        .fg(Color::Cyan)
        .add_modifier(Modifier::UNDERLINED)
}

fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

#[test]
fn a_link_label_and_destination_carry_the_link_style() {
    let text = render("[guide](https://example.com/docs)", 80);
    assert_eq!(
        spans(&text),
        [vec![
            piece("guide", link()),
            piece(" (", Style::new()),
            piece("https://example.com/docs", link()),
            piece(")", Style::new()),
        ]]
    );
}

#[test]
fn an_autolink_inside_strong_text_is_styled_alone_and_keeps_the_strong_style_after_it() {
    let text = render("**see <https://example.com> now**", 80);
    assert_eq!(
        spans(&text),
        [vec![
            piece("see ", bold()),
            piece("https://example.com", link().add_modifier(Modifier::BOLD)),
            piece(" now", bold()),
        ]]
    );
}

#[test]
fn an_email_autolink_shows_the_address_without_mailto_in_the_link_style() {
    let text = render("<user@example.com>", 80);
    assert_eq!(spans(&text), [vec![piece("user@example.com", link())]]);
}

#[test]
fn a_quote_inside_a_list_item_gets_the_bar_after_the_list_indent() {
    let text = render("- item\n\n  > quoted", 80);
    assert_eq!(rows(&text), ["- item", "", "  │ quoted"]);
}

#[test]
fn cjk_strong_pairing_resumes_after_a_link() {
    let text = render("[链接](https://example.com) **粗体：**文字", 80);
    assert_eq!(rows(&text), ["链接 (https://example.com) 粗体：文字"]);
    assert_eq!(bold_pieces(&text), ["粗体："]);
}

#[test]
fn an_asterisk_decoded_from_an_entity_is_not_half_of_a_delimiter() {
    for source in ["&ast;*粗体：**文字", "*&ast;粗体：**文字"] {
        let text = render(source, 80);
        assert_eq!(rows(&text), ["**粗体：**文字"], "{source}");
        assert!(bold_pieces(&text).is_empty(), "{source}");
    }
}

#[test]
fn a_delimiter_followed_by_a_space_does_not_open_strong_text() {
    let text = render("** 粗体：**文字", 80);
    assert_eq!(rows(&text), ["** 粗体：**文字"]);
    assert!(bold_pieces(&text).is_empty());
}

#[test]
fn adjacent_delimiters_do_not_make_empty_strong_text() {
    let text = render("a****b", 80);
    assert_eq!(rows(&text), ["a****b"]);
    assert!(bold_pieces(&text).is_empty());
}

#[test]
fn strong_text_right_after_a_code_block_in_a_list_item_starts_its_own_row() {
    let text = render("- ```\n  x\n  ```\n  **粗体：**文字", 80);
    assert_eq!(rows(&text), ["- ", "", "    x", "  粗体：文字"]);
    assert_eq!(bold_pieces(&text), ["粗体："]);
}

#[test]
fn a_wide_character_wider_than_the_code_budget_starts_no_empty_row() {
    // Width 3 leaves one column after the two-column indent; each wide
    // character takes its own row and no character is dropped.
    let text = render("```\n中文\n```", 3);
    assert_eq!(rows(&text), ["  中", "  文"]);
}

#[test]
fn a_code_row_fills_the_budget_exactly_before_it_wraps() {
    // Width 7 leaves five columns after the indent: "abcde" fills them.
    let text = render("```\nabcdef\n```", 7);
    let code = Style::new().fg(Color::Yellow);
    assert_eq!(
        spans(&text),
        [
            vec![piece("  ", Style::new()), piece("abcde", code)],
            vec![piece("  ", Style::new()), piece("f", code)],
        ]
    );
}
