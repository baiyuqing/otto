//! `State` transitions of the interaction kernel: the selection after a
//! refresh, focus order, shortcuts, and field editing at UTF-8 character
//! boundaries (cursors and limits are byte offsets).

use super::*;

fn row(id: &str) -> Row {
    Row {
        id: id.into(),
        ..Row::default()
    }
}

fn rows(ids: &[&str]) -> Vec<Row> {
    ids.iter().map(|id| row(id)).collect()
}

fn action(id: &str) -> Action {
    Action {
        id: id.into(),
        enabled: true,
        ..Action::default()
    }
}

fn field(id: &str, value: &str, max_bytes: usize) -> Field {
    Field {
        id: id.into(),
        value: value.into(),
        max_bytes,
        ..Field::default()
    }
}

/// A view with one field `name` holding `猫a`: bytes 0..3 are `猫`, byte 3 is `a`.
fn cat_field() -> View {
    View {
        fields: vec![field("name", "猫a", 16)],
        ..View::default()
    }
}

#[test]
fn rows_arriving_later_ignore_a_default_row_that_is_not_listed() {
    let mut view = View {
        collection: true,
        default_row: Some("missing".into()),
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(state.selected_row, None);

    view.rows = rows(&["a", "b"]);
    state.reconcile(&view);
    assert_eq!(state.selected_row.as_deref(), Some("a"));
}

#[test]
fn a_default_row_arriving_later_anchors_the_neighbor_after_its_removal() {
    let mut view = View {
        collection: true,
        default_row: Some("b".into()),
        ..View::default()
    };
    let mut state = State::new(&view);
    view.rows = rows(&["a", "b", "c"]);
    state.reconcile(&view);
    assert_eq!(state.selected_row.as_deref(), Some("b"));

    // `b` was at index 1; the row now at index 1 is selected.
    view.rows = rows(&["a", "c"]);
    state.reconcile(&view);
    assert_eq!(state.selected_row.as_deref(), Some("c"));
}

#[test]
fn a_refresh_resets_the_document_scroll_only_when_the_selection_changes() {
    let mut view = View {
        rows: rows(&["a", "b"]),
        ..View::default()
    };
    let mut state = State::new(&view);
    state.scroll = 4;

    view.rows = rows(&["b", "a"]);
    state.reconcile(&view);
    assert_eq!(state.selected_row.as_deref(), Some("a"));
    assert_eq!(state.scroll, 4);

    view.rows = rows(&["b"]);
    state.reconcile(&view);
    assert_eq!(state.selected_row.as_deref(), Some("b"));
    assert_eq!(state.scroll, 0);
}

#[test]
fn a_refresh_keeps_a_listed_action_and_replaces_a_removed_one() {
    let mut view = View {
        actions: vec![action("accept"), action("reject")],
        default_action: Some("accept".into()),
        ..View::default()
    };
    let mut state = State::new(&view);
    state.handle(&view, Intent::MoveAction(1));
    assert_eq!(state.selected_action.as_deref(), Some("reject"));

    state.reconcile(&view);
    assert_eq!(state.selected_action.as_deref(), Some("reject"));

    view.actions = vec![action("accept"), action("retry")];
    state.reconcile(&view);
    assert_eq!(state.selected_action.as_deref(), Some("accept"));
}

#[test]
fn a_default_action_that_is_not_listed_is_never_selected() {
    let view = View {
        actions: vec![Action {
            enabled: false,
            ..action("apply")
        }],
        default_action: Some("missing".into()),
        ..View::default()
    };
    let state = State::new(&view);
    assert_eq!(state.selected_action, None);
}

#[test]
fn an_unedited_draft_follows_a_new_server_value() {
    let mut view = View {
        fields: vec![field("name", "旧值", 32)],
        ..View::default()
    };
    let mut state = State::new(&view);
    view.fields[0].value = "新的值".into();
    state.reconcile(&view);
    assert_eq!(state.drafts["name"], "新的值");
}

#[test]
fn the_field_cursor_starts_after_the_last_character_in_bytes() {
    let state = State::new(&cat_field());
    assert_eq!(state.field_cursor("name"), 4);
}

#[test]
fn a_cursor_inside_a_new_wide_character_moves_to_its_start() {
    let mut view = View {
        fields: vec![field("name", "ab", 16)],
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(state.field_cursor("name"), 2);

    // Byte 2 is inside `猫` (bytes 0..3) of the new value.
    view.fields[0].value = "猫x".into();
    state.reconcile(&view);
    assert_eq!(state.drafts["name"], "猫x");
    assert_eq!(state.field_cursor("name"), 0);
}

#[test]
fn backspace_edits_the_focused_field_and_only_a_search_view_turns_it_into_a_query() {
    let view = cat_field();
    let mut state = State::new(&view);
    assert_eq!(state.focus, Focus::Field("name".into()));
    assert_eq!(state.handle(&view, Intent::Backspace), None);
    assert_eq!(state.drafts["name"], "猫");
    assert_eq!(state.field_cursor("name"), 3);

    let search = View {
        collection: true,
        search: Some("猫a".into()),
        ..View::default()
    };
    let mut state = State::new(&search);
    assert_eq!(
        state.handle(&search, Intent::Backspace),
        Some(Activation::Action {
            id: "otto:search".into(),
            row: None,
            fields: BTreeMap::from([("query".into(), "猫".into())]),
        })
    );
}

#[test]
fn a_shortcut_while_a_field_has_focus_activates_nothing() {
    let view = View {
        fields: vec![field("note", "", 16)],
        actions: vec![Action {
            shortcut: Some('s'),
            ..action("save")
        }],
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(state.focus, Focus::Field("note".into()));
    assert_eq!(state.handle(&view, Intent::Shortcut('s')), None);
    assert_eq!(state.focus, Focus::Field("note".into()));

    state.handle(&view, Intent::NextFocus);
    assert_eq!(state.focus, Focus::Actions);
    assert_eq!(
        state.handle(&view, Intent::Shortcut('S')),
        Some(Activation::Action {
            id: "save".into(),
            row: None,
            fields: BTreeMap::from([("note".into(), String::new())]),
        })
    );
}

#[test]
fn a_shortcut_activates_the_enabled_action_that_owns_the_key() {
    let view = View {
        actions: vec![
            Action {
                shortcut: Some('a'),
                ..action("accept")
            },
            Action {
                shortcut: Some('r'),
                ..action("reject")
            },
        ],
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(
        state.handle(&view, Intent::Shortcut('R')),
        Some(Activation::Action {
            id: "reject".into(),
            row: None,
            fields: BTreeMap::new(),
        })
    );
    assert_eq!(state.selected_action.as_deref(), Some("reject"));
}

#[test]
fn focus_steps_forward_and_backward_through_rows_fields_and_actions() {
    let view = View {
        rows: rows(&["r"]),
        fields: vec![field("name", "", 8)],
        actions: vec![action("ok")],
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(state.focus, Focus::Rows);
    let name = Focus::Field("name".into());
    for (intent, expected) in [
        (Intent::NextFocus, name.clone()),
        (Intent::NextFocus, Focus::Actions),
        (Intent::NextFocus, Focus::Rows),
        (Intent::PreviousFocus, Focus::Actions),
        (Intent::PreviousFocus, name),
    ] {
        state.handle(&view, intent.clone());
        assert_eq!(state.focus, expected, "after {intent:?}");
    }
}

#[test]
fn arrows_and_pages_on_the_action_bar_move_the_list_selection() {
    let view = View {
        rows: rows(&["a", "b", "c"]),
        actions: vec![action("open")],
        default_action: Some("open".into()),
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(state.focus, Focus::Actions);

    state.handle(&view, Intent::Move(1));
    assert_eq!(state.selected_row.as_deref(), Some("b"));
    assert_eq!(state.scroll, 0);

    // A page longer than the list stops at the last row.
    state.page_rows = 5;
    state.handle(&view, Intent::Page(1));
    assert_eq!(state.selected_row.as_deref(), Some("c"));
    assert_eq!(state.scroll, 0);
    state.handle(&view, Intent::Page(-1));
    assert_eq!(state.selected_row.as_deref(), Some("a"));
    assert_eq!(state.focus, Focus::Actions);
}

#[test]
fn vertical_actions_step_one_choice_in_the_pressed_direction() {
    let view = View {
        actions: vec![action("first"), action("second"), action("third")],
        vertical_actions: true,
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(state.focus, Focus::Actions);
    assert_eq!(state.selected_action.as_deref(), Some("first"));
    for (delta, expected) in [(1, "second"), (1, "third"), (-1, "second")] {
        state.handle(&view, Intent::Move(delta));
        assert_eq!(state.selected_action.as_deref(), Some(expected));
    }
}

#[test]
fn horizontal_action_moves_stop_at_the_first_and_last_enabled_action() {
    let view = View {
        actions: vec![action("accept"), action("reject")],
        ..View::default()
    };
    let mut state = State::new(&view);
    state.handle(&view, Intent::MoveAction(1));
    state.handle(&view, Intent::MoveAction(1));
    assert_eq!(state.selected_action.as_deref(), Some("reject"));
    state.handle(&view, Intent::MoveAction(-3));
    assert_eq!(state.selected_action.as_deref(), Some("accept"));
}

#[test]
fn text_that_would_pass_the_byte_limit_is_not_inserted() {
    let view = View {
        fields: vec![field("short", "", 2), field("ascii", "abc", 3)],
        ..View::default()
    };
    let mut state = State::new(&view);
    assert_eq!(state.focus, Focus::Field("short".into()));
    // `猫` is 3 bytes, over the 2-byte limit of an empty field.
    state.handle(&view, Intent::Text("猫".into()));
    assert_eq!(state.drafts["short"], "");
    // `é` (2 bytes) fills the limit; the following `a` would make 3.
    state.handle(&view, Intent::Text("éa".into()));
    assert_eq!(state.drafts["short"], "é");

    state.handle(&view, Intent::NextFocus);
    assert_eq!(state.focus, Focus::Field("ascii".into()));
    state.handle(&view, Intent::Text("d".into()));
    assert_eq!(state.drafts["ascii"], "abc");
}

#[test]
fn cursor_keys_move_by_whole_characters_in_bytes() {
    let view = cat_field();
    let mut state = State::new(&view);
    for (intent, expected) in [
        (Intent::Left, 3),
        (Intent::Left, 0),
        (Intent::Right, 3),
        (Intent::Right, 4),
        (Intent::Right, 4),
        (Intent::Home, 0),
        (Intent::End, 4),
    ] {
        state.handle(&view, intent.clone());
        assert_eq!(state.field_cursor("name"), expected, "after {intent:?}");
    }
    assert_eq!(state.drafts["name"], "猫a");
}

#[test]
fn up_and_down_in_a_field_step_one_character_and_a_zero_move_stays() {
    let view = cat_field();
    let mut state = State::new(&view);
    state.handle(&view, Intent::Left);
    assert_eq!(state.field_cursor("name"), 3);
    for (delta, expected) in [(0, 3), (-1, 0), (1, 3), (1, 4)] {
        state.handle(&view, Intent::Move(delta));
        assert_eq!(state.field_cursor("name"), expected, "after Move({delta})");
    }
}

#[test]
fn delete_removes_the_character_after_the_cursor_and_is_a_noop_at_the_end() {
    let view = cat_field();
    let mut state = State::new(&view);
    state.handle(&view, Intent::Home);
    state.handle(&view, Intent::Delete);
    assert_eq!(state.drafts["name"], "a");
    assert_eq!(state.field_cursor("name"), 0);

    state.handle(&view, Intent::End);
    state.handle(&view, Intent::Delete);
    assert_eq!(state.drafts["name"], "a");
    assert_eq!(state.field_cursor("name"), 1);
}
