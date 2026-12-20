//! Composer edits by character offset, line start and end, and the end of a
//! history recall when the recalled line is edited.

use super::*;

fn text(composer: &Composer) -> String {
    composer.input.iter().collect()
}

fn typed(value: &str) -> Composer {
    let mut composer = Composer::new(Vec::new());
    composer.insert_text(value);
    composer
}

#[test]
fn recall_is_reported_until_the_recalled_line_is_edited() {
    let mut composer = Composer::new(vec!["第一".into(), "second".into()]);
    composer.edit(Edit::PreviousHistory);
    assert_eq!(text(&composer), "second");
    assert!(composer.recalling());

    composer.insert_text("!");
    assert!(!composer.recalling());
    // The edited line is the new draft: recall starts again from the newest
    // line, and walking forward past it restores the edit.
    composer.edit(Edit::PreviousHistory);
    assert_eq!(text(&composer), "second");
    composer.edit(Edit::NextHistory);
    assert_eq!(text(&composer), "second!");
}

#[test]
fn every_edit_resets_the_suggestion_selection() {
    let mut composer = typed("/sk");
    for edit in [
        Edit::Insert("i".into()),
        Edit::Newline,
        Edit::Backspace,
        Edit::Delete,
        Edit::Clear,
    ] {
        composer.suggestion = 2;
        composer.edit(edit.clone());
        assert_eq!(composer.suggestion, 0, "after {edit:?}");
    }
}

#[test]
fn newline_inserts_a_line_break_at_the_cursor_and_moves_past_it() {
    let mut composer = typed("猫猫");
    composer.edit(Edit::Left);
    composer.edit(Edit::Newline);
    assert_eq!(text(&composer), "猫\n猫");
    assert_eq!(composer.cursor, 2);
}

#[test]
fn backspace_at_the_start_and_delete_at_the_end_change_nothing() {
    let mut composer = typed("猫a");
    composer.edit(Edit::Home);
    composer.edit(Edit::Backspace);
    assert_eq!((text(&composer), composer.cursor), ("猫a".into(), 0));
    composer.edit(Edit::End);
    composer.edit(Edit::Delete);
    assert_eq!((text(&composer), composer.cursor), ("猫a".into(), 2));
}

#[test]
fn delete_removes_the_character_under_the_cursor() {
    let mut composer = typed("猫a");
    composer.edit(Edit::Home);
    composer.edit(Edit::Delete);
    assert_eq!(text(&composer), "a");
    assert_eq!(composer.cursor, 0);
}

#[test]
fn right_moves_one_character_and_stops_at_the_end() {
    let mut composer = typed("猫a");
    composer.edit(Edit::Home);
    composer.edit(Edit::Right);
    assert_eq!(composer.cursor, 1);
    composer.edit(Edit::Right);
    composer.edit(Edit::Right);
    assert_eq!(composer.cursor, 2);
}

#[test]
fn a_remembered_line_is_recalled_before_the_seeded_history() {
    let mut composer = Composer::new(vec!["older".into()]);
    composer.remember("被记住的");
    composer.edit(Edit::PreviousHistory);
    assert_eq!(text(&composer), "被记住的");
    composer.edit(Edit::PreviousHistory);
    assert_eq!(text(&composer), "older");
}

#[test]
fn line_start_and_line_end_stay_inside_the_current_line() {
    // Character offsets: a0 b1 猫2 \n3 c4 d5 \n6 e7, length 8.
    let mut composer = typed("ab猫\ncd\ne");
    let mut bounds = |cursor: usize| {
        composer.cursor = cursor;
        composer.edit(Edit::LineStart);
        let start = composer.cursor;
        composer.cursor = cursor;
        composer.edit(Edit::LineEnd);
        (start, composer.cursor)
    };
    assert_eq!(bounds(1), (0, 3));
    assert_eq!(bounds(5), (4, 6));
    assert_eq!(bounds(8), (7, 8));
}
