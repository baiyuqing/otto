//! Phases of an input pinned above the composer: queued, sending, uncertain
//! and delivered.
use super::*;
use otto_serve_protocol::events::{USER_MESSAGE, WireEvent};

async fn local() -> (tempfile::TempDir, tempfile::TempDir, Arc<Controller>, App) {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        Arc::new(otto_application::fixtures::controller(workspace.path(), sessions.path()).await);
    let app = App::new(&Backend::Local(&controller));
    (workspace, sessions, controller, app)
}

fn enter_text(app: &mut App, controller: &Controller, text: &str) -> Option<Action> {
    app.composer.set_input(text);
    app.handle_key(
        enter(),
        &Backend::Local(controller),
        &CancellationToken::new(),
    )
}

fn echo(app: &mut App, id: &str, text: &str) {
    app.apply_event(&WireEvent {
        event_type: USER_MESSAGE.into(),
        text: text.into(),
        input_id: id.into(),
        ..Default::default()
    });
}

fn phases(app: &App) -> Vec<(InputPhase, Option<String>)> {
    app.pinned_inputs
        .rows(&app.queued_input)
        .into_iter()
        .map(|row| (row.phase, row.input_id))
        .collect()
}

fn user_entries(app: &App) -> Vec<&Entry> {
    app.entries
        .iter()
        .filter(|entry| entry.kind == Some(EntryKind::User))
        .collect()
}

/// Queues one input while a turn runs and returns its id.
async fn queued(app: &mut App, controller: &Controller, text: &str) -> String {
    assert_eq!(enter_text(app, controller, &format!("/queue {text}")), None);
    controller
        .input_submissions()
        .unwrap()
        .into_iter()
        .find(|record| record.text == text)
        .unwrap()
        .id
}

/// Takes the queued input for a turn, as `submit_queued_input` does at idle.
fn send(app: &mut App, controller: &Controller) {
    app.end_turn();
    assert!(matches!(
        app.submit_queued_input(&Backend::Local(controller), &CancellationToken::new()),
        Some(Action::LocalPrompt { .. })
    ));
}

#[tokio::test]
async fn explicit_queue_while_busy_pins_the_input_without_a_transcript_entry() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let id = queued(&mut app, &controller, "next question").await;
    assert!(user_entries(&app).is_empty());
    assert_eq!(phases(&app), vec![(InputPhase::Queued, Some(id.clone()))]);
    // The durable record exists for /inputs and /recover.
    let records = controller.input_submissions().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, id);
    assert_eq!(records[0].text, "next question");
}

#[tokio::test]
async fn an_idle_submit_appends_its_entry_after_the_batch_flush() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    assert!(enter_text(&mut app, &controller, "direct").is_none());
    assert!(user_entries(&app).is_empty());
    let due = app.prompt_batch_deadline(&controller).unwrap();
    assert!(matches!(
        app.flush_prompt_batch(&controller, due),
        Some(Action::LocalPrompt { .. })
    ));
    assert_eq!(user_entries(&app).len(), 1);
    assert!(phases(&app).is_empty());
}

#[tokio::test]
async fn the_sending_row_exists_until_the_echo_and_the_entry_is_appended_last() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let id = queued(&mut app, &controller, "next question").await;
    send(&mut app, &controller);
    assert!(!app.queued_input.is_queued());
    assert_eq!(phases(&app), vec![(InputPhase::Sending, Some(id.clone()))]);
    assert!(user_entries(&app).is_empty());

    app.push_system("assistant output of the running turn");
    echo(&mut app, &id, "next question");
    assert!(phases(&app).is_empty(), "the echo removes the sending row");
    let last = app.entries.last().unwrap();
    assert_eq!(last.input_id, id);
    assert_eq!(last.raw, "next question");
    assert!(last.input_label.contains("delivered"));
    assert_eq!(user_entries(&app).len(), 1);
}

#[tokio::test]
async fn a_turn_ending_without_evidence_leaves_an_uncertain_row_until_recover() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let id = queued(&mut app, &controller, "lost input").await;
    send(&mut app, &controller);
    app.settle_pinned_input(&id, "lost input", SendOutcome::Uncertain, String::new());
    assert_eq!(
        phases(&app),
        vec![(InputPhase::Uncertain, Some(id.clone()))]
    );
    assert!(user_entries(&app).is_empty());

    assert_eq!(
        enter_text(&mut app, &controller, &format!("/recover {id}")),
        None
    );
    assert!(phases(&app).is_empty(), "/recover removes the row");
    assert_eq!(app.composer.input.iter().collect::<String>(), "lost input");
}

#[tokio::test]
async fn a_late_echo_resolves_an_uncertain_row_and_appends_the_entry() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let id = queued(&mut app, &controller, "late input").await;
    send(&mut app, &controller);
    app.settle_pinned_input(&id, "late input", SendOutcome::Uncertain, String::new());
    app.push_system("later output");
    echo(&mut app, &id, "late input");
    assert!(phases(&app).is_empty());
    assert_eq!(app.entries.last().unwrap().input_id, id);
    assert_eq!(user_entries(&app).len(), 1);
}

#[tokio::test]
async fn delivered_and_requeued_outcomes_leave_no_duplicate_row() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let id = queued(&mut app, &controller, "requeued input").await;
    send(&mut app, &controller);
    // The approval path queues the same input again.
    app.queued_input
        .queue("requeued input".into(), Some(id.clone()));
    app.settle_pinned_input(&id, "requeued input", SendOutcome::Requeued, String::new());
    assert_eq!(phases(&app), vec![(InputPhase::Queued, Some(id.clone()))]);

    send(&mut app, &controller);
    app.settle_pinned_input(
        &id,
        "requeued input",
        SendOutcome::Delivered,
        format!("[{id}] delivered"),
    );
    assert!(phases(&app).is_empty());
    assert_eq!(
        user_entries(&app).len(),
        1,
        "a delivery without an echo still appends the entry once"
    );
    echo(&mut app, &id, "requeued input");
    assert_eq!(user_entries(&app).len(), 1);
}

#[tokio::test]
async fn rows_list_uncertain_then_sending_then_the_queue_in_order() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let first = queued(&mut app, &controller, "one").await;
    send(&mut app, &controller);
    app.settle_pinned_input(&first, "one", SendOutcome::Uncertain, String::new());
    app.start_turn();
    let second = queued(&mut app, &controller, "two").await;
    send(&mut app, &controller);
    app.start_turn();
    let third = queued(&mut app, &controller, "three").await;
    let fourth = queued(&mut app, &controller, "four").await;
    assert_eq!(
        phases(&app),
        vec![
            (InputPhase::Uncertain, Some(first)),
            (InputPhase::Sending, Some(second)),
            (InputPhase::Queued, Some(third)),
            (InputPhase::Queued, Some(fourth)),
        ]
    );
}

#[tokio::test]
async fn ctrl_u_withdraws_the_first_queued_input_and_leaves_other_rows() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let first = queued(&mut app, &controller, "first").await;
    let second = queued(&mut app, &controller, "second").await;
    app.composer.set_input("keep this draft");
    app.handle_key(
        control_u(),
        &Backend::Local(&controller),
        &CancellationToken::new(),
    );
    assert_eq!(phases(&app), vec![(InputPhase::Queued, Some(second))]);
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.raw == format!("[{first}] withdrawn; no turn started"))
    );
    let record = controller
        .input_submissions()
        .unwrap()
        .into_iter()
        .find(|record| record.id == first)
        .unwrap();
    assert_eq!(record.state, "withdrawn");
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "keep this draft",
        "Ctrl+U with a queued input does not clear the draft"
    );

    // With nothing queued, Ctrl+U clears the draft.
    app.queued_input.clear();
    app.handle_key(
        control_u(),
        &Backend::Local(&controller),
        &CancellationToken::new(),
    );
    assert!(app.composer.input.is_empty());
}

#[tokio::test]
async fn starting_the_turn_moves_the_input_into_the_transcript_before_the_output() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let id = queued(&mut app, &controller, "next question").await;
    send(&mut app, &controller);
    assert_eq!(phases(&app), vec![(InputPhase::Sending, Some(id.clone()))]);

    app.begin_pinned_input_turn(&id, "next question", format!("[{id}] accepted"));
    app.push_system("assistant output");
    assert!(
        phases(&app).is_empty(),
        "the Sending row ends with the turn start"
    );
    let users = user_entries(&app);
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].input_id, id);
    assert!(
        app.entries.iter().position(|entry| entry.input_id == id)
            < app
                .entries
                .iter()
                .position(|entry| entry.raw == "assistant output")
    );

    // No delivery evidence at the end of the turn: the row comes back as
    // Uncertain, and the entry stays in the transcript once.
    app.settle_pinned_input(&id, "next question", SendOutcome::Uncertain, String::new());
    assert_eq!(
        phases(&app),
        vec![(InputPhase::Uncertain, Some(id.clone()))]
    );
    assert_eq!(user_entries(&app).len(), 1);
    // Delivered or requeued outcomes leave no row.
    app.pinned_inputs.remove(&id);
    app.settle_pinned_input(&id, "next question", SendOutcome::Delivered, String::new());
    assert!(phases(&app).is_empty());
}
