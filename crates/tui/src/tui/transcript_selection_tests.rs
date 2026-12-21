//! Regression through the same animation callback used by all TUI event loops.
use super::*;
use crossterm::event::{KeyModifiers, MouseEvent};
use ratatui::{backend::TestBackend, style::Modifier};
use unicode_width::UnicodeWidthStr;

/// Exercise the terminal mouse mapping and the event handler, not just the
/// transcript hit-test: only a press/release on one authored hint toggles.
#[tokio::test]
async fn clicking_a_real_tool_hint_expands_and_collapses_but_lookalikes_do_not() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    app.entries = vec![
        entries::Entry {
            kind: Some(entries::EntryKind::Assistant),
            raw: "fake (Ctrl+O)".into(),
            ..Default::default()
        },
        entries::Entry {
            kind: Some(entries::EntryKind::Tool),
            tool_name: "bash".into(),
            tool_done: true,
            tool_output: "fake (Ctrl+O)\ntwo\nthree\nfour\nfive\nsix".into(),
            ..Default::default()
        },
    ];
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let cancel = CancellationToken::new();

    for (needle, expected) in [
        ("fake (Ctrl+O)", false),
        ("… +2 lines (Ctrl+O)", true),
        ("(Ctrl+O to collapse)", false),
    ] {
        redraw(&mut terminal, &mut app).unwrap();
        let area = app.transcript_selection.area();
        let buffer = terminal.backend().buffer();
        let (col, row) = (area.top()..area.bottom())
            .find_map(|row| {
                let text: String = (area.left()..area.right())
                    .filter_map(|col| buffer.cell((col, row)))
                    .map(|cell| cell.symbol())
                    .collect();
                text.find(needle).map(|byte| {
                    let hint = needle.find("(Ctrl+O").expect("hint in needle");
                    (area.x + text[..byte + hint].width() as u16, row)
                })
            })
            .expect("hint visible in transcript");
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let event = map_terminal_event(TermEvent::Mouse(MouseEvent {
                kind,
                column: col,
                row,
                modifiers: KeyModifiers::NONE,
            }))
            .expect("mouse selection event");
            apply_input(&mut app, &mut terminal, event, &cancel, &backend)
                .await
                .unwrap();
        }
        assert_eq!(app.show_details, expected, "click on {needle}");
    }
}

#[test]
fn web_links_exclude_gutters_punctuation_and_non_web_targets() {
    let mut cache = transcript::render_cache::RenderCache::default();
    let raw = "看 (http://example.org/a?q=x&b=1). file:///tmp/a https://name@example.org";
    cache.sync(
        &[entries::Entry {
            kind: Some(entries::EntryKind::User),
            raw: raw.into(),
            ..Default::default()
        }],
        false,
        120,
    );
    let url = "http://example.org/a?q=x&b=1";
    let start = crate::cli::repl::USER_MARK.width() + "看 (".width();
    for col in 0..120 {
        assert_eq!(
            cache.link_at(0, col).as_deref(),
            (start..start + url.len()).contains(&col).then_some(url),
            "column {col}"
        );
    }
}

#[tokio::test]
async fn only_clicking_a_visible_wrapped_web_address_launches_it() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    let url = "https://github.com/example/example-repository/issues/193";
    app.entries = vec![entries::Entry {
        kind: Some(entries::EntryKind::Assistant),
        raw: format!("查看：{url}。"),
        ..Default::default()
    }];
    let mut terminal = Terminal::new(TestBackend::new(42, 24)).unwrap();
    let cancel = CancellationToken::new();
    redraw(&mut terminal, &mut app).unwrap();
    let area = app.transcript_selection.area();
    let (col, row) = (area.top()..area.bottom())
        .find_map(|row| {
            (area.left()..area.right())
                .find(|&col| {
                    terminal
                        .backend()
                        .buffer()
                        .cell((col, row))
                        .unwrap()
                        .symbol()
                        == "9"
                })
                .map(|col| (col, row))
        })
        .expect("issue number visible");
    for phase in [
        DragPhase::Start,
        DragPhase::Extend,
        DragPhase::End,
        DragPhase::Start,
        DragPhase::End,
    ] {
        assert!(!crate::cli::login::launched(url));
        apply_input(
            &mut app,
            &mut terminal,
            TuiEvent::Select { phase, col, row },
            &cancel,
            &backend,
        )
        .await
        .unwrap();
    }
    assert!(crate::cli::login::launched(url));
}

#[tokio::test]
async fn stationary_transcript_drag_ticks_copy_offscreen_and_stop() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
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
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&app::Backend::Local(&controller));
    app.composer.set_input("line one\ncopy me");
    let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
    redraw(&mut terminal, &mut app).unwrap();
    // Last editable row above the footer, aligned with the first line after `❯ `.
    let y = (0..8)
        .find(|y| {
            (0..40)
                .filter_map(|x| terminal.backend().buffer().cell((x, *y)))
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("copy me")
        })
        .expect("editable second draft row");
    let x = layout::SIDE_MARGIN + 2;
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
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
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
    assert_eq!(app.scroll, Some(app.max_scroll));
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
