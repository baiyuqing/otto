//! Regression through the same animation callback used by all TUI event loops.
use super::*;
use ratatui::{backend::TestBackend, style::Modifier};

#[tokio::test]
async fn stationary_transcript_drag_ticks_copy_offscreen_and_stop() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&app::Backend::Local(&controller));
    app.entries = vec![entries::Entry {
        kind: Some(entries::EntryKind::User),
        raw: (0..80).map(|n| format!("row {n:03}\n")).collect(),
        ..Default::default()
    }];
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    app.scroll = Some(20);
    redraw(&mut terminal, &mut app).unwrap();
    let bottom = app.transcript_selection.area().bottom() - 1;
    apply_selection(&mut app, &mut terminal, DragPhase::Start, 3, 2).unwrap();
    assert!(render::animation_tick(&mut app));
    assert_eq!(
        app.scroll,
        Some(20),
        "holding inside viewport does not scroll"
    );

    apply_selection(&mut app, &mut terminal, DragPhase::Start, 3, 2).unwrap();
    apply_selection(&mut app, &mut terminal, DragPhase::Extend, 12, bottom).unwrap();
    for step in 1..=25 {
        assert!(render::animation_tick(&mut app));
        redraw(&mut terminal, &mut app).unwrap();
        assert_eq!(
            app.scroll,
            Some(20 + step),
            "stationary bottom drag must advance"
        );
    }
    let copied = apply_selection(&mut app, &mut terminal, DragPhase::End, 12, bottom)
        .unwrap()
        .unwrap();
    assert!(
        copied.contains("row 022"),
        "copy retains the now offscreen anchor: {copied}"
    );
    assert!(
        copied.contains("row 040"),
        "copy includes offscreen intermediate rows"
    );
    assert!(
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|cell| cell.modifier.contains(Modifier::REVERSED))
    );
    let stopped = app.scroll;
    assert!(!render::animation_tick(&mut app));
    assert_eq!(app.scroll, stopped, "release stops autoscroll");

    apply_selection(&mut app, &mut terminal, DragPhase::Start, 12, 2).unwrap();
    apply_selection(&mut app, &mut terminal, DragPhase::Extend, 12, 0).unwrap();
    for step in 1..=25 {
        render::animation_tick(&mut app);
        redraw(&mut terminal, &mut app).unwrap();
        assert_eq!(
            app.scroll,
            Some(45 - step),
            "stationary top drag must advance"
        );
    }
    let copied = apply_selection(&mut app, &mut terminal, DragPhase::End, 12, 0)
        .unwrap()
        .unwrap();
    assert!(
        copied.contains("row 047"),
        "reverse copy retains offscreen anchor: {copied}"
    );
    assert!(copied.contains("row 030"));
    apply_selection(&mut app, &mut terminal, DragPhase::Start, 4, 2).unwrap();
    assert!(
        apply_selection(&mut app, &mut terminal, DragPhase::End, 4, 2)
            .unwrap()
            .is_none()
    );
    // Composer/footer starts use the existing screen-selection path.
    apply_selection(&mut app, &mut terminal, DragPhase::Start, 4, 23).unwrap();
    assert!(app.selection.is_some());
    assert!(!app.transcript_selection.active());
}

#[tokio::test]
async fn drag_in_multiline_draft_copies_text_and_a_plain_click_copies_nothing() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&app::Backend::Local(&controller));
    app.composer.set_input("line one\ncopy me");
    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    redraw(&mut terminal, &mut app).unwrap();
    // Last editable row above the footer, aligned with the first line after `❯ `.
    let (x, y) = (layout::SIDE_MARGIN + 2, 4);
    let mut drag = |phase, col| apply_selection(&mut app, &mut terminal, phase, col, y).unwrap();
    assert_eq!(drag(DragPhase::Start, x), None);
    assert_eq!(drag(DragPhase::Extend, x + 6), None);
    assert_eq!(drag(DragPhase::End, x + 6).as_deref(), Some("copy me"));
    assert_eq!(drag(DragPhase::Start, x), None);
    assert_eq!(drag(DragPhase::End, x), None);
}

#[tokio::test]
async fn transcript_drag_clamps_and_keys_cancel() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    app.entries = vec![entries::Entry {
        kind: Some(entries::EntryKind::User),
        raw: (0..80).map(|n| format!("row {n:03}\n")).collect(),
        ..Default::default()
    }];
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    redraw(&mut terminal, &mut app).unwrap();
    let bottom = app.transcript_selection.area().bottom() - 1;
    apply_selection(&mut app, &mut terminal, DragPhase::Start, 3, 2).unwrap();
    apply_selection(&mut app, &mut terminal, DragPhase::Extend, 12, bottom).unwrap();
    assert!(render::animation_tick(&mut app));
    assert_eq!(app.scroll, Some(app.max_scroll.get()));
    app.start_turn();
    apply_selection(&mut app, &mut terminal, DragPhase::Extend, 12, 0).unwrap();
    let old = app.scroll.unwrap();
    render::animation_tick(&mut app);
    assert_eq!(app.scroll, Some(old - 1), "active turn uses same tick");
    app.scroll = Some(0);
    redraw(&mut terminal, &mut app).unwrap();
    render::animation_tick(&mut app);
    assert_eq!(app.scroll, Some(0), "top clamps without underflow");
    apply_input(
        &mut app,
        &mut terminal,
        TuiEvent::Key(KeyEvent::from(crossterm::event::KeyCode::Esc)),
        &CancellationToken::new(),
        &backend,
    )
    .await
    .unwrap();
    assert!(!app.transcript_selection.active(), "key cancels held drag");
    app.end_turn();
    assert!(!render::animation_tick(&mut app));
}
