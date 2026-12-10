use super::*;
use otto_core::model::{InputDelivery, InputSource};

async fn local() -> (tempfile::TempDir, tempfile::TempDir, Arc<Controller>, App) {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = Arc::new(otto::fixtures::controller(workspace.path(), sessions.path()).await);
    let app = App::new(&Backend::Local(&controller));
    (workspace, sessions, controller, app)
}

fn local_enter(app: &mut App, controller: &Controller) -> Option<Action> {
    app.handle_key(
        enter(),
        &Backend::Local(controller),
        &CancellationToken::new(),
    )
}

#[tokio::test]
async fn image_only_and_mixed_drafts_are_never_journaled_as_text() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    for text in ["", "describe this"] {
        app.composer.set_input(text);
        app.draft_images
            .push(otto_core::model::Block::image("iVBORw0KGgo=", "image/png"));
        assert_eq!(
            local_enter(&mut app, &controller),
            Some(Action::ImagePrompt)
        );
        assert_eq!(app.composer.input.iter().collect::<String>(), text);
        assert_eq!(app.draft_images.len(), 1);
        assert!(controller.input_submissions().unwrap().is_empty());
        app.draft_images.clear();
    }
}

#[tokio::test]
async fn a_busy_turn_does_not_consume_or_queue_an_image_draft() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.composer.set_input("keep this draft");
    app.draft_images
        .push(otto_core::model::Block::image("iVBORw0KGgo=", "image/png"));
    app.start_turn();
    assert_eq!(local_enter(&mut app, &controller), None);
    assert!(!app.queued_input.is_queued());
    assert!(app.queued_steer.is_none());
    assert_eq!(app.draft_images.len(), 1);
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "keep this draft"
    );
}

fn flush_pending(app: &mut App, controller: &Controller) -> Option<Action> {
    app.flush_prompt_batch(
        controller,
        tokio::time::Instant::now() + std::time::Duration::from_secs(2),
    )
}

#[tokio::test]
async fn batch_flush_persists_and_identical_batches_have_distinct_ids() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    let mut ids = Vec::new();
    for _ in 0..2 {
        app.composer.set_input("source of truth");
        assert!(local_enter(&mut app, &controller).is_none());
        let Some(Action::LocalPrompt {
            text,
            input_id,
            delivery,
        }) = flush_pending(&mut app, &controller)
        else {
            panic!("batch must retain its stable identity")
        };
        assert_eq!(text, "source of truth");
        assert_eq!(delivery, InputDelivery::Direct);
        let saved = controller.input_submissions().unwrap();
        let record = saved
            .iter()
            .find(|record| record.id == input_id)
            .expect("durable record before dispatch");
        assert_eq!(record.text, text);
        assert_eq!(record.state, "pending");
        assert_eq!(record.provenance.source, InputSource::Tui);
        assert!(app.composer.input.is_empty());
        assert!(
            app.entries
                .iter()
                .any(|entry| entry.input_id == input_id && entry.raw == text)
        );
        ids.push(input_id);
    }
    assert_ne!(ids[0], ids[1]);
    assert_eq!(controller.input_submissions().unwrap().len(), 2);
}

#[tokio::test]
async fn failed_save_retains_original_editor_and_does_not_dispatch() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    controller
        .current_session_opt()
        .unwrap()
        .handle()
        .close()
        .unwrap();
    app.composer.set_input("do not lose my draft");
    assert_eq!(local_enter(&mut app, &controller), None);
    assert_eq!(flush_pending(&mut app, &controller), None);
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "do not lose my draft"
    );
    assert!(app.requests.is_empty());
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.raw.contains("original draft retained"))
    );
}

#[tokio::test]
async fn delayed_write_queue_carries_ids_through_busy_to_idle_without_overwrite() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.enqueue(
        0,
        Request::Command(backend::Command::Rename("renamed".into())),
    );
    app.composer.set_input("queued input");
    assert_eq!(local_enter(&mut app, &controller), None);
    let record = controller.input_submissions().unwrap().pop().unwrap();
    assert_eq!(record.provenance.delivery, InputDelivery::Queued);
    app.composer.set_input("second input remains draft");
    assert_eq!(local_enter(&mut app, &controller), None);
    assert!(app.composer.input.is_empty());
    assert_eq!(controller.input_submissions().unwrap().len(), 2);
    let (ticket, _) = app.requests[0].clone();
    app.apply_completion(Completion {
        mutation: true,
        ticket,
        result: Ok(Reply::Operation {
            message: String::new(),
            info: controller.info(),
            history: None,
            prompt: None,
        }),
    });
    let action = app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new());
    assert!(
        matches!(action, Some(Action::LocalPrompt { input_id, delivery: InputDelivery::Queued, .. }) if input_id == record.id)
    );
}

#[tokio::test]
async fn busy_enter_race_to_idle_keeps_id_queued_without_admission() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn(); // Actual controller is idle; stale UI must not steer or start early.
    app.composer.set_input("race input");
    assert_eq!(local_enter(&mut app, &controller), None);
    let record = controller.input_submissions().unwrap().pop().unwrap();
    assert_eq!(record.provenance.delivery, InputDelivery::Queued);
    assert!(app.requests.is_empty());
    assert!(app.drain_actions().is_empty());
    assert!(
        app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new())
            .is_none()
    );
    app.end_turn();
    assert!(
        matches!(app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new()),
        Some(Action::LocalPrompt { input_id, delivery: InputDelivery::Queued, .. }) if input_id == record.id)
    );
    assert!(
        app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new())
            .is_none()
    );
}

#[tokio::test]
async fn recovery_is_explicit_session_scoped_draft_and_does_not_replay() {
    let (_workspace, _sessions, controller, _app) = local().await;
    let record = controller
        .prepare_input("uncertain effect", InputDelivery::Direct)
        .unwrap();
    controller
        .update_input_submission(&record.id, "accepted", None)
        .unwrap();
    // A fresh UI has no queued action, even when admission happened before loss.
    let mut app = App::new(&Backend::Local(&controller));
    app.refresh_tasks(&Backend::Local(&controller));
    assert!(app.drain_actions().is_empty());
    assert!(!app.queued_input.is_queued());
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.raw.contains("Unconfirmed input delivery: 1"))
    );
    app.composer.set_input(&format!("/recover {}", record.id));
    assert_eq!(local_enter(&mut app, &controller), None);
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "uncertain effect"
    );
    assert!(!controller.has_input(&record.id));
    controller.new_session().await.unwrap();
    assert!(controller.input_submissions().unwrap().is_empty());
}

#[tokio::test]
async fn withdrawn_queue_is_recoverable_by_id_without_execution() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.enqueue(
        0,
        Request::Command(backend::Command::Rename("pending".into())),
    );
    app.composer.set_input("withdraw me");
    local_enter(&mut app, &controller);
    let record = controller.input_submissions().unwrap().pop().unwrap();
    app.handle_key(
        control_u(),
        &Backend::Local(&controller),
        &CancellationToken::new(),
    );
    assert!(!app.queued_input.is_queued());
    assert_eq!(
        controller.input_submissions().unwrap()[0].state,
        "withdrawn"
    );
    assert!(!controller.has_input(&record.id));
}

#[tokio::test]
async fn process_restart_restores_uncertain_intent_only_not_an_action() {
    let (workspace, sessions, controller, mut app) = local().await;
    app.composer.set_input("uncertain after process loss");
    local_enter(&mut app, &controller);
    assert!(flush_pending(&mut app, &controller).is_some());
    let record = controller.input_submissions().unwrap().pop().unwrap();
    controller
        .update_input_submission(&record.id, "accepted", None)
        .unwrap();
    controller
        .notification_mailbox()
        .unwrap()
        .enqueue(otto_core::mailbox::Notification {
            id: record.id.clone(),
            text: record.text.clone(),
            kind: Some(otto_core::mailbox::NotificationKind::UserMessage),
            input_provenance: Some(record.provenance),
            ..Default::default()
        })
        .unwrap();
    let path = controller.info().session_path;
    controller.close().unwrap();
    let restarted = otto::fixtures::controller(workspace.path(), sessions.path()).await;
    restarted.resume_session(&path).await.unwrap();
    let mut restored = App::new(&Backend::Local(&restarted));
    restored.refresh_tasks(&Backend::Local(&restarted));
    assert_eq!(restarted.input_submissions().unwrap()[0].id, record.id);
    assert!(restored.drain_actions().is_empty());
    assert!(!restored.queued_input.is_queued());
    assert!(!restarted.has_input(&record.id));
    assert!(
        !restarted
            .notification_mailbox()
            .unwrap()
            .queued()
            .iter()
            .any(|entry| entry.notification.id == record.id)
    );

    assert!(
        restored
            .entries
            .iter()
            .any(|entry| entry.raw.contains("Unconfirmed input delivery: 1"))
    );
}

#[test]
fn no_session_input_events_live_only_in_the_handle() {
    use otto_session::SessionHandle;
    let header = otto_core::session::Header {
        id: "memory-session".into(),
        ..Default::default()
    };
    let memory = otto::runtime::builder::MemoryHandle::new(header.clone());
    memory
        .append_input_submissions("recoverable during process lifetime")
        .unwrap();
    assert!(memory.path().is_empty());
    assert_eq!(memory.input_submission_events().unwrap().len(), 1);
    let restarted = otto::runtime::builder::MemoryHandle::new(header);
    assert!(restarted.input_submission_events().unwrap().is_empty());
}

#[tokio::test]
async fn active_enter_waits_then_delivers_original_id_and_source() {
    use otto::fixtures::subagent_doubles::{FakeProvider, assistant_text, match_any};
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Default::default())]);
    let release = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    provider.set_hook(Arc::new({
        let release = release.clone();
        let calls = calls.clone();
        move |_, _| {
            let first = calls.fetch_add(1, Ordering::SeqCst) == 0;
            let release = release.clone();
            Box::pin(async move {
                if first {
                    release.notified().await;
                }
            })
        }
    }));
    otto::runtime::builder::TEST_PROVIDERS
        .lock()
        .unwrap()
        .push((workspace.path().to_string_lossy().into_owned(), provider));
    let controller = Arc::new(otto::fixtures::controller(workspace.path(), sessions.path()).await);
    let running = tokio::spawn({
        let controller = controller.clone();
        async move {
            controller
                .prompt("initial task", &mut |_| {}, &CancellationToken::new())
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut app = App::new(&Backend::Local(&controller));
    app.start_turn();
    app.composer.set_input("active guidance");
    local_enter(&mut app, &controller);
    let record = controller.input_submissions().unwrap().pop().unwrap();
    assert!(app.requests.is_empty());
    assert!(controller.steering_messages().unwrap().is_empty());
    assert!(!controller.has_input(&record.id));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    app.end_turn();
    let Some(Action::LocalPrompt {
        text,
        input_id,
        delivery,
    }) = app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new())
    else {
        panic!("queued turn")
    };
    assert_eq!(input_id, record.id);
    assert_eq!(delivery, InputDelivery::Queued);
    controller.set_next_input_id(Some(input_id));
    let mut provenance = otto_core::model::InputProvenance::local(InputSource::Tui);
    provenance.delivery = delivery;
    controller.set_next_input_provenance(Some(provenance));
    controller
        .prompt(&text, &mut |_| {}, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(controller.has_input(&record.id));
    let mut resumed = App::new(&Backend::Local(&controller));
    resumed.refresh_tasks(&Backend::Local(&controller));
    assert!(
        !resumed
            .entries
            .iter()
            .any(|entry| entry.raw.contains("/recover"))
    );
    resumed.composer.set_input("/inputs");
    assert_eq!(local_enter(&mut resumed, &controller), None);
    assert!(
        resumed
            .entries
            .iter()
            .any(|entry| { entry.raw.contains(&record.id) && entry.raw.contains("delivered") })
    );
    let delivered = controller
        .history()
        .into_iter()
        .find(|message| message.input_id == record.id)
        .unwrap();
    assert_eq!(delivered.input_provenance.unwrap().source, InputSource::Tui);
    assert_eq!(
        delivered.input_provenance.unwrap().delivery,
        InputDelivery::Queued
    );
}

#[tokio::test]
async fn queued_id_is_held_during_wait_and_drains_after_wake_finishes() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.enqueue(
        0,
        Request::Command(backend::Command::Rename("pending".into())),
    );
    app.composer.set_input("after children finish");
    local_enter(&mut app, &controller);
    let id = app.queued_input.local_input_id().unwrap().to_owned();
    app.writes.clear();
    app.start_operation("waiting for children");
    assert!(
        app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new())
            .is_none()
    );
    assert_eq!(app.queued_input.local_input_id(), Some(id.as_str()));
    app.end_turn();
    let action = app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new());
    assert!(matches!(action, Some(Action::LocalPrompt { input_id, .. }) if input_id == id));
}

#[test]
fn identical_text_events_are_deduplicated_by_id_not_content() {
    let (mut app, _) = app();
    for id in ["first", "second", "first"] {
        app.apply_event(&WireEvent {
            event_type: USER_MESSAGE.into(),
            text: "same words".into(),
            input_id: id.into(),
            ..Default::default()
        });
    }
    let entries: Vec<_> = app
        .entries
        .iter()
        .filter(|entry| entry.kind == Some(EntryKind::User))
        .collect();
    assert_eq!(entries.len(), 2);
    assert_ne!(entries[0].id, entries[1].id);
}

#[tokio::test]
async fn long_busy_input_is_not_subjected_to_steering_admission_limits() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    let text = "x".repeat(32_001);
    app.composer.set_input(&text);
    local_enter(&mut app, &controller);
    let record = controller.input_submissions().unwrap().pop().unwrap();
    assert!(app.requests.is_empty());
    assert_eq!(record.state, "pending");
    assert!(!controller.has_input(&record.id));
    assert_eq!(record.text, text);
    assert!(
        app.entries.iter().all(|entry| entry.input_id != record.id),
        "a queued input is pinned above the composer, not a transcript entry"
    );
    assert!(
        app.pinned_inputs
            .rows(&app.queued_input)
            .iter()
            .any(|row| { row.input_id.as_deref() == Some(record.id.as_str()) && row.text == text })
    );
}

#[tokio::test]
async fn session_change_in_refresh_drops_the_queued_prompt_and_its_input_id() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.enqueue(
        0,
        Request::Command(backend::Command::Rename("pending".into())),
    );
    app.composer.set_input("queued before the change");
    local_enter(&mut app, &controller);
    assert!(app.queued_input.local_input_id().is_some());

    app.info.session_id = "previous-session".into();
    app.refresh(&Backend::Local(&controller));

    assert!(!app.queued_input.is_queued());
    assert_eq!(app.queued_input.local_input_id(), None);
    app.writes.clear();
    app.queued_input.queue("/help".into(), None);
    let action = app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new());
    assert!(!matches!(action, Some(Action::LocalPrompt { .. })));
}

#[tokio::test]
async fn interrupt_enter_prioritizes_without_steering_and_withdraw_keeps_draft() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    for text in ["first", "second"] {
        app.composer.set_input(text);
        assert_eq!(local_enter(&mut app, &controller), None);
    }
    app.composer.set_input("interrupt next");
    let action = app.handle_key(
        KeyEvent::new(KeyCode::Enter, crossterm::event::KeyModifiers::CONTROL),
        &Backend::Local(&controller),
        &CancellationToken::new(),
    );
    assert_eq!(action, Some(Action::CancelTurn));
    assert!(app.requests.is_empty());
    assert!(app.queued_steer.is_none());
    assert_eq!(app.queued_input.text(), Some("interrupt next"));
    assert!(
        app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new())
            .is_none()
    );
    app.composer.set_input("preserve draft");
    app.handle_key(
        control_u(),
        &Backend::Local(&controller),
        &CancellationToken::new(),
    );
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "preserve draft"
    );
    assert_eq!(app.queued_input.text(), Some("first"));
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.raw.contains("withdrawn; no turn started")),
        "the withdrawn input is reported in the transcript"
    );
    assert!(
        app.pinned_inputs
            .rows(&app.queued_input)
            .iter()
            .all(|row| row.text != "interrupt next"),
        "the withdrawn row leaves the pinned rows"
    );
    app.end_turn();
    for expected in ["first", "second"] {
        assert!(
            matches!(app.submit_queued_input(&Backend::Local(&controller), &CancellationToken::new()),
            Some(Action::LocalPrompt { text, .. }) if text == expected)
        );
    }
    assert!(!app.queued_input.is_queued());
}

#[tokio::test]
async fn ctrl_u_with_nothing_queued_clears_the_draft_of_a_busy_local_app() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    app.composer.set_input("draft to clear");
    let action = app.handle_key(
        control_u(),
        &Backend::Local(&controller),
        &CancellationToken::new(),
    );
    assert_eq!(action, None);
    assert!(app.composer.input.is_empty());
    assert!(!app.queued_input.is_queued());
    assert!(app.queued_steer.is_none());
    assert!(app.requests.is_empty());
    assert!(
        app.entries
            .iter()
            .all(|entry| !entry.raw.contains("withdrawn"))
    );
    assert!(app.busy());
}

#[tokio::test]
async fn queued_body_is_pinned_and_delivery_appends_only_its_id() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    app.start_turn();
    for _ in 0..2 {
        app.composer.set_input("same body\nsecond line");
        local_enter(&mut app, &controller);
    }
    let records = controller.input_submissions().unwrap();
    assert_eq!(records.len(), 2);
    app.refresh(&Backend::Local(&controller));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
    terminal
        .draw(|frame| crate::tui::render::draw(frame, &mut app))
        .unwrap();
    let rendered = format!("{}", terminal.backend());
    assert_eq!(rendered.matches("same body").count(), 2);
    assert_eq!(
        rendered.matches("same body…").count(),
        2,
        "a multi-line text shows its first line and an ellipsis"
    );
    assert_eq!(rendered.matches("second line").count(), 0);
    assert!(rendered.contains("Ctrl+U"));
    assert!(
        app.entries
            .iter()
            .all(|entry| entry.kind != Some(EntryKind::User)),
        "queued inputs are not transcript entries"
    );
    app.apply_event(&WireEvent {
        event_type: USER_MESSAGE.into(),
        text: records[0].text.clone(),
        input_id: records[0].id.clone(),
        ..Default::default()
    });
    let users: Vec<_> = app
        .entries
        .iter()
        .filter(|entry| entry.kind == Some(EntryKind::User))
        .collect();
    assert_eq!(
        users.len(),
        1,
        "only the delivered input is in the transcript"
    );
    assert_eq!(users[0].input_id, records[0].id);
    assert!(users[0].input_label.contains("delivered"));
}
