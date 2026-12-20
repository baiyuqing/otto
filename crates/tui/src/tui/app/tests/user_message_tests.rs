//! Tests for the `user_message` event in `App::apply_event` (`app/events.rs`):
//! guidance resolution, identity-bearing rows and echo deduplication.

use super::*;

const UNKNOWN_ORIGIN: &str = "source=unknown transport=unknown delivery=unknown";

fn user_message(text: &str, input_id: &str) -> WireEvent {
    WireEvent {
        event_type: USER_MESSAGE.into(),
        text: text.into(),
        input_id: input_id.into(),
        ..Default::default()
    }
}

fn rows(app: &App) -> Vec<(&str, &str)> {
    app.entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry.raw.as_str()))
        .collect()
}

/// Up recalls the newest prompt the composer remembers.
fn recalled(app: &mut App) -> String {
    app.composer.set_input("");
    app.composer.edit(Edit::PreviousHistory);
    app.composer.input.iter().collect()
}

/// Without an input id, delivered guidance is matched by its text.
#[test]
fn a_user_message_resolves_queued_guidance_with_the_same_text() {
    let (mut app, _remote) = super::app();
    app.queued_steer = Some(steer(1, "use the main branch", Status::Queued));
    app.apply_event(&user_message("an unrelated message", ""));
    assert_eq!(app.queued_steer.as_ref().map(|steer| steer.id), Some(1));
    app.apply_event(&user_message("use the main branch", ""));
    assert!(app.queued_steer.is_none());
}

fn queued_with_input(text: &str, input_id: &str) -> SteerMessage {
    SteerMessage {
        input_id: input_id.into(),
        ..steer(4, text, Status::Queued)
    }
}

/// With an input id, delivered guidance is matched by that id: the queued
/// item and a pending Ctrl+U recall of it are resolved.
#[test]
fn a_user_message_resolves_queued_guidance_with_the_same_input_id() {
    let (mut app, _remote) = super::app();
    app.queued_steer = Some(queued_with_input("use the main branch", "in_1"));
    app.recalling_steer = app.queued_steer.clone();
    app.apply_event(&user_message("use the main branch", "in_1"));
    assert!(app.queued_steer.is_none());
    assert!(app.recalling_steer.is_none());
    assert_eq!(rows(&app), [("input-in_1", "use the main branch")]);
}

/// The same text under another input id is another submission, so the
/// queued item stays queued and withdrawable.
#[test]
fn a_user_message_with_another_input_id_keeps_queued_guidance_with_the_same_text() {
    let (mut app, _remote) = super::app();
    app.queued_steer = Some(queued_with_input("use the main branch", "in_2"));
    app.recalling_steer = app.queued_steer.clone();
    app.apply_event(&user_message("use the main branch", "in_1"));
    assert_eq!(
        app.queued_steer
            .as_ref()
            .map(|steer| steer.input_id.as_str()),
        Some("in_2")
    );
    assert_eq!(
        app.recalling_steer
            .as_ref()
            .map(|steer| steer.input_id.as_str()),
        Some("in_2")
    );
    assert_eq!(rows(&app), [("input-in_1", "use the main branch")]);
}

/// The delivered row carries the stable input id and the origin, labelled the
/// same way as the row history replays for the same message.
#[test]
fn an_identity_bearing_user_message_appends_a_labelled_row() {
    let (mut app, _remote) = super::app();
    // A row of an earlier rendering that carries the same input id.
    app.entries.push(Entry {
        id: "user-0".into(),
        input_id: "in_1".into(),
        kind: Some(EntryKind::User),
        raw: "hello".into(),
        ..Entry::default()
    });
    app.apply_event(&user_message("hello", "in_1"));
    let row = app.entries.last().unwrap();
    assert_eq!(row.id, "input-in_1");
    assert_eq!(row.input_id, "in_1");
    assert_eq!(
        row.input_label,
        format!("[in_1] {UNKNOWN_ORIGIN} / delivered")
    );
    let replayed = entries::entries_from_history(&[otto_core::model::Message {
        input_id: "in_1".into(),
        ..otto_assembly::fixtures::user("hello")
    }])
    .0;
    assert_eq!(row.input_label, replayed[0].input_label);
}

#[test]
fn a_user_message_marks_only_the_row_with_its_input_id_delivered() {
    let (mut app, _remote) = super::app();
    app.push_system("an earlier notice");
    app.entries.push(Entry {
        id: "input-in_1".into(),
        input_id: "in_1".into(),
        kind: Some(EntryKind::User),
        raw: "hello".into(),
        input_label: "[in_1] Tui / Direct / pending".into(),
        ..Entry::default()
    });
    app.apply_event(&user_message("hello", "in_1"));
    let labels: Vec<_> = app
        .entries
        .iter()
        .map(|entry| entry.input_label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            String::new(),
            format!("[in_1] {UNKNOWN_ORIGIN} / delivered")
        ]
    );
}

#[test]
fn an_attached_user_message_appends_a_row_and_settles_only_its_own_echo() {
    let (mut app, _remote) = super::app();
    assert!(app.attached);
    app.awaiting_user_echo = Some("my prompt".into());
    app.apply_event(&user_message("another client's prompt", ""));
    assert_eq!(app.awaiting_user_echo.as_deref(), Some("my prompt"));
    app.apply_event(&user_message("my prompt", ""));
    assert_eq!(app.awaiting_user_echo, None);
    assert_eq!(
        rows(&app),
        [
            ("user-0", "another client's prompt"),
            ("user-1", "my prompt")
        ]
    );
}

/// The local TUI already remembered its own prompt at submission, so only a
/// prompt from elsewhere enters the recall history here.
#[test]
fn a_local_user_message_is_remembered_only_when_it_is_not_the_expected_echo() {
    let (mut app, _remote) = super::app();
    app.attached = false;
    app.awaiting_user_echo = Some("my prompt".into());
    app.apply_event(&user_message("my prompt", ""));
    assert_eq!(app.awaiting_user_echo, None);
    assert_eq!(recalled(&mut app), "", "the echo is not remembered twice");
    assert_eq!(rows(&app), [("user-0", "my prompt")]);

    let (mut app, _remote) = super::app();
    app.attached = false;
    app.apply_event(&user_message("a wake turn prompt", ""));
    assert_eq!(recalled(&mut app), "a wake turn prompt");
    assert_eq!(rows(&app), [("user-0", "a wake turn prompt")]);
}

/// The optimistic row is the last user row with the same text; any other last
/// row means the event is a new message.
#[test]
fn a_local_user_message_is_a_duplicate_only_of_the_same_last_user_row() {
    let (mut app, _remote) = super::app();
    app.attached = false;
    app.entries.push(Entry {
        id: "user-0".into(),
        kind: Some(EntryKind::User),
        raw: "an earlier prompt".into(),
        ..Entry::default()
    });
    app.optimistic_user_echo = Some("my prompt".into());
    app.apply_event(&user_message("my prompt", ""));
    assert_eq!(
        rows(&app),
        [("user-0", "an earlier prompt"), ("user-1", "my prompt")]
    );
    assert_eq!(app.optimistic_user_echo.as_deref(), Some("my prompt"));
}
