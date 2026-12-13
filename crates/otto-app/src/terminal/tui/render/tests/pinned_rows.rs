//! Tests for banded rows above the composer.

use super::*;

#[tokio::test]
async fn model_feedback_is_pinned_in_a_banded_row_above_the_composer() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries = (0..12)
        .map(|index| Entry {
            kind: Some(EntryKind::Assistant),
            raw: format!("old transcript row {index}"),
            ..Default::default()
        })
        .collect();
    app.scroll = Some(0);
    app.show_composer_notice("Thinking: high. Saved to profile.");

    let width = 72;
    let height = 12;
    let rows = screen_rows(&mut app, width, height);
    let banner_row = rows
        .iter()
        .position(|row| row.contains("◆ UPDATED  Thinking: high. Saved to profile."))
        .expect("model feedback row");
    assert!(
        rows[banner_row + 1].contains("Enter no action · Esc no action"),
        "{rows:?}"
    );
    assert!(
        !app.entries
            .iter()
            .any(|entry| entry.raw.contains("Thinking: high")),
        "model feedback must not be a transcript entry"
    );

    let buffer = drawn(&mut app, width, height);
    for x in SIDE_MARGIN..width - SIDE_MARGIN {
        assert_eq!(
            buffer.cell((x, banner_row as u16)).map(|cell| cell.bg),
            Some(QUEUED_BACKGROUND),
            "model feedback must shade the full content row at x={x}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn streamed_prompt_busy_appears_once_and_expires_without_a_transcript_entry() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    let entries = app.entries.len();
    let busy = otto_runtime::app::PROMPT_ACTIVE;
    let mut event = otto_serve_protocol::events::WireEvent {
        event_type: "agent_error".into(),
        error: busy.into(),
        ..Default::default()
    };
    assert!(app.apply_event(&event));
    assert!(app.apply_event(&event));
    let rows = screen_rows(&mut app, 80, 24);
    assert_eq!(rows.iter().filter(|row| row.contains(busy)).count(), 1);
    assert!(
        rows.iter()
            .any(|row| row.contains(&format!("◆ BUSY  {busy}")))
    );
    assert_eq!(app.entries.len(), entries);

    tokio::time::advance(std::time::Duration::from_secs(5)).await;
    assert!(crate::terminal::tui::render::animation_tick(&mut app));
    assert!(
        !screen_rows(&mut app, 80, 24)
            .iter()
            .any(|row| row.contains(busy))
    );
    assert_eq!(app.entries.len(), entries);

    event.error = format!("session save failed: {busy}; reconcile before retrying");
    assert!(app.apply_event(&event));
    assert!(app.composer_notice_lines().is_empty());
    assert_eq!(app.entries.last().unwrap().raw, event.error);
}

#[tokio::test]
async fn multiline_model_feedback_uses_one_banded_row_per_message() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.show_composer_notice(
        "Switched to profile terra (provider chatgpt, model gpt-terra). Set as default profile.\nThinking: medium",
    );

    let (width, height) = (100, 12);
    let rows = screen_rows(&mut app, width, height);
    let profile_row = rows
        .iter()
        .position(|row| row.contains("Set as default profile."))
        .expect("profile feedback row");
    assert!(rows[profile_row + 1].contains("◆ UPDATED  Thinking: medium"));
    assert!(rows.iter().all(|row| !row.contains(r"\x0a")), "{rows:?}");

    let buffer = drawn(&mut app, width, height);
    for y in profile_row as u16..=profile_row as u16 + 1 {
        for x in SIDE_MARGIN..width - SIDE_MARGIN {
            assert_eq!(
                buffer.cell((x, y)).map(|cell| cell.bg),
                Some(QUEUED_BACKGROUND),
                "each feedback row must be fully shaded at ({x}, {y})"
            );
        }
    }
}

#[tokio::test]
async fn queued_input_is_pinned_in_a_banded_row_above_the_composer() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries = (0..12)
        .map(|index| Entry {
            kind: Some(EntryKind::Assistant),
            raw: format!("old transcript row {index}"),
            ..Default::default()
        })
        .collect();
    app.scroll = Some(0);
    app.start_turn();
    app.queued_input
        .queue("/memory search vim".to_string(), None);
    app.apply_event(&otto_serve_protocol::events::WireEvent {
        event_type: otto_serve_protocol::events::USER_MESSAGE.into(),
        text: "guidance for current turn".into(),
        ..Default::default()
    });

    let width = 100;
    let height = 12;
    let rows = screen_rows(&mut app, width, height);
    let divider = rows
        .iter()
        .position(|row| row.contains("Enter no action · Esc cancels turn"))
        .expect("queued divider");
    assert!(!rows[..divider].iter().any(|row| row.contains("◆ QUEUED")));
    assert!(
        !rows.iter().any(|row| row.contains("❯ Queued next input")),
        "queued input must not be a transcript entry: {rows:?}"
    );

    assert!(rows[divider + 1].contains('❯'));
    app.queued_input.queue("next prompt".into(), None);
    let rows = screen_rows(&mut app, width, height);
    let header = rows
        .iter()
        .position(|row| row.contains("Queued 2 · Ctrl+U withdraw next"))
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert!(rows[header + 1].contains("/memory search vim"), "{rows:?}");
    assert!(rows[header + 2].contains("next prompt"), "{rows:?}");
    assert!(
        rows[header + 3].contains("Enter no action · Esc cancels turn"),
        "{rows:?}"
    );
    app.queued_input.withdraw();
    let rows = screen_rows(&mut app, width, height);
    assert!(
        rows.iter().any(|row| row.contains("Queued 1 · Ctrl+U")),
        "{rows:?}"
    );
    assert!(rows.iter().all(|row| !row.contains("/memory search vim")));
}

/// Guidance the active turn has accepted but not delivered is pinned above
/// the composer, so the frame says both that it waits and how to take it back.
#[tokio::test]
async fn queued_guidance_draws_in_the_banner_and_the_composer_title() {
    use crate::terminal::tui::backend::{Completion, Reply};
    use otto_core::agent::steering::{Message, Status};

    let (_workspace, _sessions, mut app) = app_fixture().await;
    let message = |status| Message {
        input_provenance: None,
        id: 3,
        text: "use the other branch".to_string(),
        status,
        input_id: "steer:turn:1".to_string(),
    };
    // The run's own read is what paints the queued guidance; the frame test
    // goes through it rather than setting the field directly.
    let read = |app: &mut App, messages| {
        let ticket = app.refresh_steering();
        app.apply_completion(Completion {
            mutation: true,
            ticket,
            result: Ok(Reply::Steering(messages)),
        });
    };
    app.start_turn();
    read(&mut app, vec![message(Status::Queued)]);

    let screen = rendered(&mut app, 72, 12);
    assert!(
        screen.contains("Guidance queued · Ctrl+U recall to edit")
            && screen.contains("Esc delivers guidance now"),
        "{screen}"
    );
    assert!(!screen.contains("◆ QUEUED FOR CURRENT TURN"), "{screen}");
    assert!(
        !screen.contains("❯ use the other branch"),
        "queued guidance should not remain in the composer:\n{screen}"
    );

    // A withdrawal, then a delivery, each leave nothing to draw.
    read(&mut app, vec![message(Status::Withdrawn)]);
    let screen = rendered(&mut app, 72, 12);
    assert!(!screen.contains("Guidance queued"), "{screen}");
    assert!(!screen.contains("Ctrl+U withdraw"), "{screen}");

    read(&mut app, vec![message(Status::Queued)]);
    assert!(rendered(&mut app, 72, 12).contains("Guidance queued"));
    app.apply_event(&otto_serve_protocol::events::WireEvent {
        event_type: otto_serve_protocol::events::USER_MESSAGE.into(),
        text: "use the other branch".into(),
        ..Default::default()
    });
    let screen = rendered(&mut app, 72, 12);
    assert!(!screen.contains("Guidance queued"), "{screen}");
    assert!(!screen.contains("Ctrl+U withdraw"), "{screen}");
}
