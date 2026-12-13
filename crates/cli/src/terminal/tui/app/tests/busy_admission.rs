//! Busy local input remains visible before runtime admission finishes.
use super::*;

#[tokio::test]
async fn busy_local_input_is_visible_before_admission_and_esc_preserves_the_turn() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        otto_application::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&Backend::Local(&controller));
    app.start_turn();
    app.composer.set_input("please change direction");
    assert_eq!(
        app.submit_input(&Backend::Local(&controller), &CancellationToken::new()),
        None
    );
    let rows = app.pinned_inputs.rows(&app.queued_input);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "please change direction");
    assert_eq!(rows[0].phase, InputPhase::Sending);
    let id = rows[0].input_id.clone().unwrap();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 26)).unwrap();
    terminal
        .draw(|frame| crate::terminal::tui::render::draw(frame, &mut app))
        .unwrap();
    let screen = format!("{}", terminal.backend());
    assert!(screen.contains("please change direction"), "{screen}");
    assert!(screen.contains("sending"), "{screen}");
    assert!(
        controller
            .input_submissions()
            .unwrap()
            .iter()
            .any(|r| r.id == id)
    );
    assert_eq!(
        app.handle_key(
            KeyEvent::new(KeyCode::Esc, crossterm::event::KeyModifiers::NONE),
            &Backend::Local(&controller),
            &CancellationToken::new()
        ),
        None
    );
    assert!(
        commands(&app)
            .iter()
            .any(|r| matches!(r, Request::Command(backend::Command::InterruptStep)))
    );
    let mut queued = steer(1, "please change direction", Status::Queued);
    queued.input_id = id.clone();
    app.apply_steering(vec![queued]);
    assert!(!app.pinned_inputs.contains(&id));
    assert_eq!(app.pending_steers.len(), 1);
    app.apply_event(&WireEvent {
        event_type: USER_MESSAGE.into(),
        text: "please change direction".into(),
        input_id: id.clone(),
        ..Default::default()
    });
    assert_eq!(app.entries.iter().filter(|e| e.input_id == id).count(), 1);
    assert!(app.pending_steers.is_empty());
}

#[test]
fn uncertain_admission_is_not_replayed_or_hidden_by_an_empty_snapshot() {
    let (mut app, _) = app();
    app.start_turn();
    app.pinned_inputs
        .start_admitting("input-test".into(), "keep this text".into());
    app.enqueue(
        0,
        Request::Command(backend::Command::AdmitLocalInput {
            text: "keep this text".into(),
            input_id: "input-test".into(),
        }),
    );
    let ticket = app.requests[0].0.clone();
    app.apply_completion(Completion {
        mutation: true,
        ticket,
        result: Err("admission may be uncertain".into()),
    });
    app.apply_steering(vec![]);
    let rows = app.pinned_inputs.rows(&app.queued_input);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].phase, InputPhase::Uncertain);
    assert_eq!(rows[0].text, "keep this text");
    assert!(!app.queued_input.is_queued());
}
