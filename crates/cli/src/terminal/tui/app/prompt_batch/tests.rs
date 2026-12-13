use super::*;
use crate::terminal::tui::app::OperationReceipt;

#[tokio::test]
async fn consecutive_submissions_send_once_after_the_last_quiet_window() {
    let root = tempfile::tempdir().unwrap();
    let controller =
        otto_application::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let backend = Backend::Local(&controller);
    let mut app = App::new(&backend);
    let now = Instant::now();
    for i in 0..6 {
        let time = now + Duration::from_millis(i * 800);
        let text = format!("part {i}");
        app.composer.set_input(&text);
        assert!(app.buffer_prompt(&text, &controller, time));
        assert!(app.composer.input.is_empty());
        assert_eq!(
            app.prompt_batch_deadline(&controller),
            Some(time + Duration::from_secs(1))
        );
        assert!(
            app.flush_prompt_batch(&controller, time + Duration::from_millis(999))
                .is_none()
        );
        assert!(controller.input_submissions().unwrap().is_empty());
    }
    app.composer.set_input("still typing");
    let due = now + Duration::from_secs(5);
    let Some(Action::LocalPrompt {
        text,
        input_id,
        delivery,
    }) = app.flush_prompt_batch(&controller, due)
    else {
        panic!("expected one journaled local prompt");
    };
    assert_eq!(
        text,
        "part 0\n\npart 1\n\npart 2\n\npart 3\n\npart 4\n\npart 5"
    );
    assert_eq!(delivery, otto_core::model::InputDelivery::Direct);
    assert_eq!(app.input.iter().collect::<String>(), "still typing");
    assert!(app.flush_prompt_batch(&controller, due).is_none());
    let records = controller.input_submissions().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, input_id);
    assert_eq!(records[0].text, text);
}

#[tokio::test]
async fn enter_and_escape_restore_the_batch_and_new_draft() {
    let root = tempfile::tempdir().unwrap();
    let controller =
        otto_application::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let backend = Backend::Local(&controller);
    let mut app = App::new(&backend);
    let cancel = CancellationToken::new();
    for text in ["first", "second"] {
        app.composer.set_input(text);
        assert!(
            app.handle_key(KeyEvent::from(KeyCode::Enter), &backend, &cancel)
                .is_none()
        );
    }
    assert!(app.has_prompt_batch());
    app.composer.set_input("unsent draft");
    app.handle_key(KeyEvent::from(KeyCode::Esc), &backend, &cancel);
    assert!(!app.has_prompt_batch());
    assert_eq!(
        app.input.iter().collect::<String>(),
        "first\n\nsecond\n\nunsent draft"
    );
    assert!(controller.input_submissions().unwrap().is_empty());
}

#[tokio::test]
async fn session_switch_returns_the_pending_batch_without_sending_it() {
    let root = tempfile::tempdir().unwrap();
    let controller =
        otto_application::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let backend = Backend::Local(&controller);
    let mut app = App::new(&backend);
    let now = Instant::now();
    assert!(app.buffer_prompt("first session", &controller, now));
    let mut info = app.info.clone();
    info.session_id.push_str("-next");
    app.apply_receipt(
        OperationReceipt {
            info,
            message: String::new(),
            history: Some(Vec::new()),
            draft: Some("fork draft".into()),
            prompt: None,
        },
        false,
    );
    assert!(
        app.flush_prompt_batch(&controller, now + Duration::from_secs(2))
            .is_none()
    );
    assert_eq!(
        app.input.iter().collect::<String>(),
        "first session\n\nfork draft"
    );
    assert!(controller.input_submissions().unwrap().is_empty());
}
