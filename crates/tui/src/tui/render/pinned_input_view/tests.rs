//! The queue header rule for short banners, the empty result when no row is
//! left, and cutting a row to the banner width by display columns.

use super::*;
use crate::tui::app::Backend;
use crate::tui::attach::Remote;

fn texts(lines: &[Line<'_>]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

/// An app with `texts.len()` queued local inputs `in-1`, `in-2`, ...
fn queued(texts: &[&str]) -> App {
    let remote = Remote::offline(Vec::new());
    let mut app = App::new(&Backend::Attach(&remote));
    for (index, text) in texts.iter().enumerate() {
        app.queued_input
            .queue((*text).into(), Some(format!("in-{}", index + 1)));
    }
    app
}

#[test]
fn two_rows_hold_the_header_with_one_item_but_not_with_two() {
    let app = queued(&["第一"]);
    assert_eq!(
        texts(&pinned_input_lines(&app, 60, 2)),
        ["Queued 1 · Ctrl+U withdraw next", "[in-1] 第一"]
    );
    let app = queued(&["第一", "第二"]);
    assert_eq!(
        texts(&pinned_input_lines(&app, 60, 2)),
        ["[in-1] 第一", "[in-2] 第二"]
    );
}

#[test]
fn three_rows_keep_the_header_when_items_are_hidden() {
    let app = queued(&["一", "二", "三", "四"]);
    assert_eq!(
        texts(&pinned_input_lines(&app, 60, 3)),
        ["Queued 4 · Ctrl+U withdraw next", "[in-1] 一", "+3 more"]
    );
}

#[test]
fn no_rows_left_for_the_banner_draws_nothing() {
    let app = queued(&["一", "二"]);
    assert!(pinned_input_lines(&app, 60, 0).is_empty());
}

#[test]
fn a_cut_row_keeps_every_character_that_fits_before_the_ellipsis() {
    // `[in-1] ` is 7 columns and each `猫` 2, so the row is 19 columns wide.
    let app = queued(&["猫猫猫猫猫猫"]);
    assert_eq!(
        texts(&pinned_input_lines(&app, 16, 1)),
        ["[in-1] 猫猫猫猫…"]
    );
    assert_eq!(clip("猫猫猫", 5), "猫猫…");
    assert_eq!(clip("abcdef", 4), "abc…");
    assert_eq!(clip("猫猫", 4), "猫猫");
}
