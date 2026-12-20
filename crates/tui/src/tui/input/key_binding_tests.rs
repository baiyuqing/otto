//! Key bindings of feature surfaces and the composer, as listed under
//! "TUI keys" and "Feature panels" in docs/manual/interactive-use.md.
use super::*;
use crate::tui::interaction::Action;

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn field_state() -> State {
    let mut state = State::new(&View::default());
    state.focus = Focus::Field("feedback".into());
    state
}

fn actions_state() -> State {
    let mut state = State::new(&View::default());
    state.focus = Focus::Actions;
    state
}

fn action(id: &str, label: &str, enabled: bool, shortcut: Option<char>) -> Action {
    Action {
        id: id.into(),
        label: label.into(),
        enabled,
        shortcut,
        ..Default::default()
    }
}

#[test]
fn question_mark_without_modifiers_is_the_help_key() {
    assert!(is_help(KeyEvent::from(KeyCode::Char('?'))));
    assert!(!is_help(key(KeyCode::Char('?'), KeyModifiers::CONTROL)));
    assert!(!is_help(KeyEvent::from(KeyCode::Char('/'))));
}

#[test]
fn surface_navigation_keys_map_to_the_same_intent_in_every_focus() {
    let cases = [
        (KeyCode::Esc, Intent::Back),
        (KeyCode::Tab, Intent::NextFocus),
        (KeyCode::BackTab, Intent::PreviousFocus),
        (KeyCode::Up, Intent::Move(-1)),
        (KeyCode::Down, Intent::Move(1)),
        (KeyCode::Home, Intent::Home),
        (KeyCode::End, Intent::End),
        (KeyCode::PageUp, Intent::Page(-1)),
        (KeyCode::PageDown, Intent::Page(1)),
        (KeyCode::Backspace, Intent::Backspace),
        (KeyCode::Delete, Intent::Delete),
    ];
    for state in [field_state(), actions_state()] {
        for (code, intent) in cases.clone() {
            assert_eq!(
                surface_intent(KeyEvent::from(code), &state),
                Some(intent),
                "{code:?} with focus {:?}",
                state.focus
            );
        }
    }
}

#[test]
fn horizontal_arrows_move_the_caret_inside_a_text_field() {
    let state = field_state();
    assert_eq!(
        surface_intent(KeyEvent::from(KeyCode::Left), &state),
        Some(Intent::Left)
    );
    assert_eq!(
        surface_intent(KeyEvent::from(KeyCode::Right), &state),
        Some(Intent::Right)
    );
    let state = actions_state();
    assert_eq!(
        surface_intent(KeyEvent::from(KeyCode::Left), &state),
        Some(Intent::MoveAction(-1))
    );
    assert_eq!(
        surface_intent(KeyEvent::from(KeyCode::Right), &state),
        Some(Intent::MoveAction(1))
    );
}

#[test]
fn shift_or_alt_enter_inserts_a_newline_only_in_a_text_field() {
    let field = field_state();
    let actions = actions_state();
    for modifiers in [KeyModifiers::SHIFT, KeyModifiers::ALT] {
        assert_eq!(
            surface_intent(key(KeyCode::Enter, modifiers), &field),
            Some(Intent::Text("\n".into()))
        );
        assert_eq!(
            surface_intent(key(KeyCode::Enter, modifiers), &actions),
            Some(Intent::Activate)
        );
    }
    for state in [&field, &actions] {
        assert_eq!(
            surface_intent(KeyEvent::from(KeyCode::Enter), state),
            Some(Intent::Activate)
        );
    }
}

#[test]
fn control_a_and_e_reach_line_edges_only_in_a_text_field() {
    let field = field_state();
    let actions = actions_state();
    for (ch, intent) in [('a', Intent::Home), ('e', Intent::End)] {
        assert_eq!(
            surface_intent(key(KeyCode::Char(ch), KeyModifiers::CONTROL), &field),
            Some(intent)
        );
        assert_eq!(
            surface_intent(key(KeyCode::Char(ch), KeyModifiers::CONTROL), &actions),
            None
        );
        assert_eq!(
            surface_intent(KeyEvent::from(KeyCode::Char(ch)), &field),
            Some(Intent::Text(ch.to_string()))
        );
        assert_eq!(
            surface_intent(KeyEvent::from(KeyCode::Char(ch)), &actions),
            Some(Intent::Shortcut(ch))
        );
    }
}

#[test]
fn control_or_alt_characters_are_neither_text_nor_shortcuts() {
    for state in [field_state(), actions_state()] {
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            assert_eq!(
                surface_intent(key(KeyCode::Char('x'), modifiers), &state),
                None,
                "{modifiers:?}+x with focus {:?}",
                state.focus
            );
        }
    }
    assert_eq!(
        surface_intent(key(KeyCode::Char('X'), KeyModifiers::SHIFT), &field_state()),
        Some(Intent::Text("X".into()))
    );
}

#[test]
fn composer_keys_map_to_their_edits() {
    let cases = [
        (KeyEvent::from(KeyCode::Backspace), Edit::Backspace),
        (KeyEvent::from(KeyCode::Delete), Edit::Delete),
        (KeyEvent::from(KeyCode::Left), Edit::Left),
        (KeyEvent::from(KeyCode::Right), Edit::Right),
        (KeyEvent::from(KeyCode::Home), Edit::Home),
        (KeyEvent::from(KeyCode::End), Edit::End),
        (KeyEvent::from(KeyCode::Up), Edit::PreviousHistory),
        (KeyEvent::from(KeyCode::Down), Edit::NextHistory),
        (key(KeyCode::Enter, KeyModifiers::SHIFT), Edit::Newline),
        (key(KeyCode::Enter, KeyModifiers::ALT), Edit::Newline),
        (
            key(KeyCode::Char('a'), KeyModifiers::CONTROL),
            Edit::LineStart,
        ),
        (
            key(KeyCode::Char('e'), KeyModifiers::CONTROL),
            Edit::LineEnd,
        ),
        (key(KeyCode::Char('u'), KeyModifiers::CONTROL), Edit::Clear),
    ];
    for (event, edit) in cases {
        assert_eq!(composer_edit(event), Some(edit), "{event:?}");
    }
}

#[test]
fn composer_inserts_plain_characters_and_ignores_control_or_alt_characters() {
    for ch in ['a', 'e', 'u', 'x', '中'] {
        assert_eq!(
            composer_edit(KeyEvent::from(KeyCode::Char(ch))),
            Some(Edit::Insert(ch.to_string()))
        );
    }
    assert_eq!(
        composer_edit(key(KeyCode::Char('X'), KeyModifiers::SHIFT)),
        Some(Edit::Insert("X".into()))
    );
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
        assert_eq!(composer_edit(key(KeyCode::Char('x'), modifiers)), None);
    }
    // Plain and Ctrl+Enter submit; the composer itself does not edit on them.
    assert_eq!(composer_edit(KeyEvent::from(KeyCode::Enter)), None);
    assert_eq!(
        composer_edit(key(KeyCode::Enter, KeyModifiers::CONTROL)),
        None
    );
}

#[test]
fn surface_hints_offer_action_arrows_only_with_two_enabled_actions() {
    let view = |actions| View {
        actions,
        ..View::default()
    };
    let two = view(vec![
        action("accept", "Accept", true, Some('a')),
        action("reject", "Reject", true, Some('r')),
        action("later", "Later", false, Some('l')),
    ]);
    assert_eq!(
        hints(&two, &actions_state()),
        "Tab focus · ↑/↓ navigate · ←/→ actions · Enter select · Esc back · a Accept · r Reject"
    );
    let one = view(vec![
        action("accept", "Accept", true, Some('a')),
        action("later", "Later", false, Some('l')),
    ]);
    assert_eq!(
        hints(&one, &actions_state()),
        "Tab focus · ↑/↓ navigate · Enter select · Esc back · a Accept"
    );
    let none = view(vec![action("later", "Later", false, Some('l'))]);
    assert_eq!(
        hints(&none, &actions_state()),
        "Tab focus · ↑/↓ navigate · Enter select · Esc back"
    );
}

#[test]
fn surface_hints_list_shortcuts_only_outside_a_text_field() {
    let view = View {
        actions: vec![
            action("send", "Send", true, Some('s')),
            action("cancel", "Cancel", true, None),
        ],
        ..View::default()
    };
    assert_eq!(
        hints(&view, &field_state()),
        "Tab focus · ↑/↓ navigate · ←/→ actions · Enter select · Esc back"
    );
    assert_eq!(
        hints(&view, &actions_state()),
        "Tab focus · ↑/↓ navigate · ←/→ actions · Enter select · Esc back · s Send"
    );
}

#[test]
fn only_the_session_details_view_uses_the_copy_hint() {
    let session = View {
        actions: vec![action("session-copy-id", "Copy Session ID", true, None)],
        ..View::default()
    };
    assert_eq!(
        hints(&session, &actions_state()),
        "↑/↓ select · Enter copy · Esc close"
    );
    let other = View {
        actions: vec![action("copy", "Copy", true, None)],
        ..View::default()
    };
    assert_eq!(
        hints(&other, &actions_state()),
        "Tab focus · ↑/↓ navigate · Enter select · Esc back"
    );
}
