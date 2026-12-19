//! Boundary and fence-recognition tests for the summary validators.

use super::*;

fn structured() -> String {
    REQUIRED_SUMMARY_HEADINGS
        .iter()
        .map(|heading| format!("{heading}\nbody\n"))
        .collect()
}

#[test]
fn a_summary_of_exactly_the_maximum_bytes_is_accepted() {
    let exact = "x".repeat(TURN_SUMMARY_MAXIMUM_BYTES);
    assert_eq!(
        validate_summary_message(&text_message(&exact), TURN_SUMMARY_MAXIMUM_BYTES),
        Ok(exact.clone())
    );
    assert_eq!(validate_turn_summary(&text_message(&exact)), Ok(exact));
}

#[test]
fn a_combined_summary_of_exactly_the_maximum_bytes_is_accepted() {
    let turn = "turn";
    let padding = "x".repeat(
        SUMMARY_MAXIMUM_BYTES
            - structured().len()
            - SPLIT_TURN_SUMMARY_SEPARATOR.len()
            - turn.len(),
    );
    let historical = structured() + &padding;
    let combined = combine_summary(&historical, turn).expect("exactly at the bound");
    assert_eq!(combined.len(), SUMMARY_MAXIMUM_BYTES);
    assert_eq!(combined, historical + SPLIT_TURN_SUMMARY_SEPARATOR + turn);
}

#[test]
fn blank_lines_between_sections_are_not_headings() {
    let text: String = REQUIRED_SUMMARY_HEADINGS
        .iter()
        .map(|heading| format!("{heading}\n\n  \nbody\n\n"))
        .collect();
    assert_eq!(
        validate_structured_summary(&text_message(&text)),
        Ok(text.trim().to_owned())
    );
}

#[test]
fn a_heading_indented_four_spaces_is_not_a_heading() {
    let text = structured() + "    ## Indented code";
    assert_eq!(
        validate_summary_headings(&text),
        Ok(()),
        "four leading spaces make an indented code line"
    );
    assert_eq!(
        validate_summary_headings(&(structured() + "   ## Extra")),
        Err("compaction summary has an unexpected or out-of-order heading".into()),
        "three leading spaces still make a heading"
    );
}

#[test]
fn a_tab_after_the_marker_makes_a_heading() {
    assert_eq!(
        validate_turn_summary(&text_message("##\tTabbed\nbody\n###\tDeeper")),
        Ok("Tabbed\nbody\nDeeper".into())
    );
}

#[test]
fn the_marker_stripper_leaves_lines_without_a_marker_unchanged() {
    assert_eq!(strip_turn_heading_marker("  "), "  ");
    assert_eq!(strip_turn_heading_marker("    ## four"), "    ## four");
    assert_eq!(strip_turn_heading_marker("   ## three"), "three");
}

#[test]
fn a_fence_indented_up_to_three_spaces_hides_headings() {
    let text = format!("   ```\n## Goal\n   ```\n{}", structured());
    assert_eq!(validate_summary_headings(&text), Ok(()));
    let tilde = format!(" ~~~\n## Goal\n  ~~~\n{}", structured());
    assert_eq!(validate_summary_headings(&tilde), Ok(()));
}

#[test]
fn a_fence_indented_four_spaces_is_not_a_fence() {
    let text = format!("    ```\n{}", structured());
    assert_eq!(validate_summary_headings(&text), Ok(()));
}

#[test]
fn a_shorter_run_does_not_close_a_longer_fence() {
    let text = format!("````\n```\n## Goal\n````\n{}", structured());
    assert_eq!(validate_summary_headings(&text), Ok(()));
}

#[test]
fn a_run_of_the_other_fence_character_does_not_close_a_fence() {
    let text = format!("```\n~~~\n## Goal\n```\n{}", structured());
    assert_eq!(validate_summary_headings(&text), Ok(()));
}

#[test]
fn a_run_followed_by_text_does_not_close_a_fence() {
    let text = format!("```\n```rust\n## Goal\n```\n{}", structured());
    assert_eq!(validate_summary_headings(&text), Ok(()));
}

#[test]
fn a_closing_run_followed_by_spaces_and_tabs_closes_the_fence() {
    let text = format!("```\n## Goal\n``` \t\n{}", structured());
    assert_eq!(validate_summary_headings(&text), Ok(()));
    let turn = validate_turn_summary(&text_message("```\n## Kept\n```\t \n## Stripped"));
    assert_eq!(turn, Ok("```\n## Kept\n```\t \nStripped".into()));
}
