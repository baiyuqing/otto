use super::*;

#[tokio::test]
async fn submission_is_immediately_visible_but_turn_waits_for_the_original_deadline() {
    let root = tempfile::tempdir().unwrap();
    let controller =
        otto_controller::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let mut app = App::new(&Backend::Local(&controller));
    let now = Instant::now();
    assert!(app.buffer_prompt("first", &controller, now));
    let id = controller.history().last().unwrap().input_id.clone();
    assert_eq!(controller.history().last().unwrap().text(), "first");
    assert!(app.entries.iter().any(|entry| entry.input_id == id));
    assert!(!app.queued_input.is_queued());
    assert!(app.buffer_prompt("second", &controller, now + Duration::from_millis(900)));
    let due = now + Duration::from_secs(1);
    assert_eq!(app.prompt_batch_deadline(&controller), Some(due));
    assert!(
        app.flush_prompt_batch(&controller, due - Duration::from_millis(1))
            .is_none()
    );
    assert_eq!(
        controller.history().last().unwrap().text(),
        "first\n\nsecond"
    );
    app.composer.set_input("still typing");
    let Some(Action::LocalPrompt {
        text,
        input_id,
        delivery,
    }) = app.flush_prompt_batch(&controller, due)
    else {
        panic!("expected a direct model turn");
    };
    assert_eq!(input_id, id);
    assert_eq!(text, "first\n\nsecond");
    assert_eq!(delivery, InputDelivery::Direct);
    assert_eq!(app.input.iter().collect::<String>(), "still typing");
    assert!(app.flush_prompt_batch(&controller, due).is_none());
    assert_eq!(controller.input_submissions().unwrap().len(), 1);
}

#[tokio::test]
async fn escape_withdraws_the_submission_and_preserves_new_draft() {
    let root = tempfile::tempdir().unwrap();
    let controller =
        otto_controller::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let backend = Backend::Local(&controller);
    let mut app = App::new(&backend);
    let cancel = CancellationToken::new();
    app.composer.set_input("first");
    assert!(
        app.handle_key(KeyEvent::from(KeyCode::Enter), &backend, &cancel)
            .is_none()
    );
    let id = controller.history().last().unwrap().input_id.clone();
    app.composer.set_input("unsent draft");
    app.handle_key(KeyEvent::from(KeyCode::Esc), &backend, &cancel);
    assert!(!app.has_prompt_batch());
    assert_eq!(
        app.input.iter().collect::<String>(),
        "first\n\nunsent draft"
    );
    assert!(!app.entries.iter().any(|entry| entry.input_id == id));
    assert!(controller.history().is_empty());
    assert_eq!(
        controller.input_submissions().unwrap()[0].state,
        "withdrawn"
    );
    assert!(
        app.flush_prompt_batch(&controller, Instant::now() + Duration::from_secs(2))
            .is_none()
    );
}

#[tokio::test]
async fn session_change_withdraws_before_releasing_the_original_session() {
    let root = tempfile::tempdir().unwrap();
    let controller =
        otto_controller::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let mut app = App::new(&Backend::Local(&controller));
    assert!(app.buffer_prompt("first session", &controller, Instant::now()));
    app.enqueue(0, Request::Command(backend::Command::NewSession));
    assert!(!app.has_prompt_batch());
    assert_eq!(app.input.iter().collect::<String>(), "first session");
    assert!(controller.history().is_empty());
    assert_eq!(
        controller.input_submissions().unwrap()[0].state,
        "withdrawn"
    );
}
