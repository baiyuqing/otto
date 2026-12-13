//! Scrolling must draw cached state even while a session read is blocked.

use super::*;
use ratatui::backend::TestBackend;
use std::time::Duration;

#[tokio::test]
async fn interrupt_submit_waits_for_orderly_driver_cleanup_before_next_prompt() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        Arc::new(otto_application::fixtures::controller(workspace.path(), sessions.path()).await);
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    app.start_turn();
    app.queued_input.queue("ordinary next".into(), None);
    app.composer.set_input("priority next");
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    let (sender, mut keys) = mpsc::channel(1);
    sender
        .send(TuiEvent::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::CONTROL,
        )))
        .await
        .unwrap();
    let (_sender, mut events) = mpsc::unbounded_channel();
    let parent = CancellationToken::new();
    let active = parent.child_token();
    let cleaned_up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cleanup = cleaned_up.clone();
    drive_turn(
        &mut app,
        &mut terminal,
        &mut keys,
        &mut events,
        &active,
        &backend,
        async {
            active.cancelled().await;
            // This is the active turn's orderly cancellation/cleanup boundary.
            tokio::task::yield_now().await;
            cleanup.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok::<_, ()>(())
        },
        |_, _| {},
    )
    .await
    .unwrap();
    assert!(cleaned_up.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!parent.is_cancelled());
    assert!(!app.has_actions());
    assert!(app.submit_queued_input(&backend, &parent).is_none());
    app.end_turn();
    assert!(matches!(app.submit_queued_input(&backend, &parent),
        Some(Action::LocalPrompt { text, .. }) if text == "priority next"));
    assert_eq!(app.queued_input.text(), Some("ordinary next"));
    assert!(!controller.has_input(&controller.input_submissions().unwrap()[0].id));
}

#[tokio::test]
async fn idle_draw_and_active_wheel_do_not_wait_for_session_storage() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let builder = otto_application::fixtures::builder(workspace.path(), sessions.path());
    let runtime = otto_application::fixtures::initial_runtime(&builder);
    let header = builder.create_session(&runtime).unwrap().header();
    let store = Arc::new(otto_session::Store::create_lazy(sessions.path(), header).unwrap());
    let session = otto_application::runtime::builder::SharedSession::new(store.clone());
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    let controller = Arc::new(Controller::new(builder, true, session, runner, info));
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    app.driver = Some(backend::Driver::new(backend::Connection::Local(
        controller.clone(),
    )));
    app.entries = vec![entries::Entry {
        kind: Some(entries::EntryKind::Assistant),
        raw: (0..100)
            .map(|row| format!("history row {row:03}\n\n"))
            .collect(),
        ..Default::default()
    }];
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    redraw(&mut terminal, &mut app).unwrap();
    let bottom = app.max_scroll;
    assert!(
        bottom >= 3,
        "fixture needs several scrollable transcript rows"
    );
    let original = terminal.backend().buffer().clone();

    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let storage = std::thread::spawn(move || {
        let _held = store.hold_state_for_test();
        locked_tx.send(()).unwrap();
        // A regression can block the test thread, so release on a bounded
        // fallback and report that scrolling failed to release us itself.
        release_rx.recv_timeout(Duration::from_secs(5)).is_ok()
    });
    locked_rx.recv().unwrap();

    app.poll_local_status();
    assert_eq!(
        app.submit_queued_input(&backend, &CancellationToken::new()),
        None
    );
    apply_input(
        &mut app,
        &mut terminal,
        TuiEvent::Wheel { up: true, steps: 1 },
        &CancellationToken::new(),
        &backend,
    )
    .await
    .unwrap();
    redraw(&mut terminal, &mut app).unwrap();
    assert_eq!(app.scroll, Some(bottom - 1));
    assert_ne!(terminal.backend().buffer(), &original);

    app.start_turn();
    let (sender, mut keys) = mpsc::channel(1);
    let (_events, mut events) = mpsc::unbounded_channel();
    let progress = async {
        sender
            .send(TuiEvent::Wheel { up: true, steps: 1 })
            .await
            .unwrap();
        sender.send(TuiEvent::Redraw).await.unwrap();
        // Capacity returns only after both inputs have been received. The
        // UI draws each received event before it polls this future again.
        let _permit = sender.reserve().await.unwrap();
        Ok::<_, ()>(())
    };
    drive_turn(
        &mut app,
        &mut terminal,
        &mut keys,
        &mut events,
        &CancellationToken::new(),
        &backend,
        progress,
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(app.scroll, Some(bottom - 2));
    app.scroll = Some(0);
    for (up, steps) in [(true, 64), (false, 3)] {
        apply_input(
            &mut app,
            &mut terminal,
            TuiEvent::Wheel { up, steps },
            &CancellationToken::new(),
            &backend,
        )
        .await
        .unwrap();
    }
    assert_eq!(
        app.scroll,
        Some(3),
        "batching preserves steps and reversal at the top"
    );
    release_tx.send(()).ok();
    assert!(
        storage.join().unwrap(),
        "scrolling waited for the session-store lock"
    );
}
