//! Tests for the status line, footer and busy indicators.

use super::*;

#[tokio::test]
async fn workflow_hint_is_drawn_in_main_footer_and_tracks_activity() {
    use crate::tui::app::workflow::Activity;
    use crate::tui::observer::bindings::Bindings;
    use otto_core::config::ui::ObserverBindings;

    let (_workspace, _sessions, mut app) = app_fixture().await;
    let before = app.entries.len();
    for (running, waiting, hint) in [
        (1, 0, "workflow running · F7 to view"),
        (1, 1, "workflow waiting · F7 to view"),
        (0, 1, "workflow waiting · F7 to view"),
    ] {
        app.workflow.activity = Activity::Known { running, waiting };
        for width in [MIN_TERMINAL_WIDTH, 80, 160] {
            let rows = screen_rows(&mut app, width, 20);
            assert!(footer_text(&app).contains(hint), "{rows:?}");
            assert!(!above_status_line(&rows).contains(hint));
        }
    }
    app.workflow.activity = Activity::Known {
        running: 0,
        waiting: 0,
    };
    assert!(!rendered(&mut app, 80, 20).contains("workflow waiting"));
    app.workflow.activity = Activity::Known {
        running: 0,
        waiting: 1,
    };
    app.connected = false;
    assert!(!rendered(&mut app, 80, 20).contains("workflow waiting"));
    app.connected = true;
    app.observer.bindings = Bindings::parse(&ObserverBindings {
        toggle: "F7".into(),
        ..Default::default()
    })
    .unwrap();
    let screen = rendered(&mut app, 80, 20);
    assert!(screen.contains("workflow waiting"));
    assert!(!screen.contains("F7 to view"));
    assert_eq!(app.entries.len(), before);
}

#[tokio::test]
async fn observer_hint_uses_the_configured_entry_key_not_the_back_key() {
    use crate::tui::observer::bindings::Bindings;
    use otto_core::config::ui::ObserverBindings;

    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.tasks = vec![running_task("t1", "review", "check the diff")];
    for (toggle, open, back, expected) in [
        ("F6", "", "Esc", "F6"),
        (" Alt+o ", "F7", "Esc", "Alt+o"),
        ("", "Ctrl+Left", "Ctrl+Right", "Ctrl+Left"),
    ] {
        app.observer.bindings = Bindings::parse(&ObserverBindings {
            toggle: toggle.into(),
            open: open.into(),
            back: back.into(),
        })
        .expect("valid observer bindings");
        let footer = footer_text(&app);
        assert!(
            footer.starts_with(&format!("Press {expected} to view sub-agent observer | ")),
            "{footer}"
        );
        assert!(!footer.contains(back), "{footer}");
    }
}

#[tokio::test]
async fn observer_hint_follows_task_lifecycle_and_is_absent_in_the_observer() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    assert!(!footer_text(&app).contains("sub-agent observer"));
    for status in [TaskStatus::Queued, TaskStatus::Running] {
        app.tasks = vec![Task {
            status,
            ..Task::default()
        }];
        assert!(footer_text(&app).contains("Press F6 to view sub-agent observer"));
    }
    app.screen = crate::tui::app::Screen::Observer;
    assert!(!footer_text(&app).contains("sub-agent observer"));
    assert!(!rendered(&mut app, 160, 20).contains("Press F6 to view sub-agent observer"));
    app.screen = crate::tui::app::Screen::Chat;
    app.tasks = vec![
        Task {
            status: TaskStatus::Succeeded,
            ..Task::default()
        },
        Task {
            status: TaskStatus::Failed,
            ..Task::default()
        },
        Task {
            status: TaskStatus::Canceled,
            ..Task::default()
        },
    ];
    assert!(!footer_text(&app).contains("sub-agent observer"));
}

#[tokio::test]
async fn many_tasks_show_one_footer_hint_without_transcript_messages() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.tasks = (0..5)
        .map(|index| running_task(&format!("t{index}"), "review", "check the diff"))
        .collect();
    let entries_before = app.entries.len();
    for _ in 0..2 {
        let rows = screen_rows(&mut app, 180, 20);
        let hint = "Press F6 to view sub-agent observer";
        assert_eq!(rows.join("\n").matches(hint).count(), 1);
        assert!(rows.last().expect("footer").contains(hint));
        assert!(!above_status_line(&rows).contains(hint));
    }
    assert_eq!(app.entries.len(), entries_before);
}

#[tokio::test]
async fn footer_keeps_workspace_model_context_and_warnings_on_narrow_terminals() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.info.workspace = "/Users/user/projects/sample".into();
    app.info.model = "deepseek-v4-flash".into();
    app.info.context_input_tokens_present = true;
    app.info.context_input_tokens = 500;
    app.info.context_window = 1000;
    app.status = Some("Disconnected".into());
    let row = screen_rows(&mut app, 72, MIN_TERMINAL_HEIGHT)
        .pop()
        .unwrap();
    assert!(
        row.contains("Disconnected | project sample | deepseek-v4-flash | ctx 50.0%"),
        "{row}"
    );
    assert!(!row.contains("tokens"), "{row}");
    assert!(footer_text(&app).contains("tokens"));
}

#[tokio::test]
async fn empty_startup_transcript_shows_the_otto_logo() {
    let (_workspace, _sessions, mut app) = app_fixture().await;

    let screen = screen_rows(&mut app, 80, 20).join("\n");

    assert!(screen.contains("____  __  __"), "{screen}");
    assert!(screen.contains("/ __ \\/ /_/ /____"), "{screen}");
    assert!(screen.contains("/ /_/ / __/ __/ __ \\"), "{screen}");
    assert!(screen.contains("\\____/\\__/\\__/\\____/"), "{screen}");
}

/// The spinner advances, but model phases never expose elapsed duration.
#[test]
fn the_status_line_animates_without_thinking_or_turn_duration() {
    let at = |_phase_ms, turn_ms| {
        line_text(&thinking_line(&TurnStatus {
            phase: "reasoning".into(),
            turn_elapsed: Duration::from_millis(turn_ms),
        }))
    };

    assert_eq!(at(0, 0), "⠋ reasoning");
    assert_eq!(at(0, 100), "⠙ reasoning");
    assert_eq!(at(1_000, 5_000), "⠋ reasoning");
}

/// A turn streams nothing until the model's first token, so without this
/// line the transcript sits unchanged and the terminal looks hung.
#[tokio::test]
async fn a_running_turn_shows_the_thinking_line_under_the_transcript() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries.push(Entry {
        kind: Some(EntryKind::User),
        raw: "hello otto".to_string(),
        ..Default::default()
    });

    let idle = rendered(&mut app, 50, 10);
    app.start_turn();
    let busy = rendered(&mut app, 50, 10);
    app.apply_event(&wire_frame(&Event::ToolCallStarted {
        operation_id: otto_core::model::OperationId::new("op_test").expect("operation id"),
        attempt: 1,
        tool_name: "bash".into(),
        tool_call_id: "c1".into(),
        arguments: r#"{"command":"ls"}"#.into(),
    }));
    let running = rendered(&mut app, 50, 10);
    app.end_turn();

    assert!(!idle.contains("waiting"), "idle transcript:\n{idle}");
    assert!(
        busy.contains("waiting for model"),
        "running transcript:\n{busy}"
    );
    assert!(
        running.contains("running bash") && !running.contains(r#"{"command":"ls"}"#),
        "tool transcript:\n{running}"
    );
    assert!(!rendered(&mut app, 50, 10).contains("turn"));
}

#[tokio::test]
async fn the_busy_composer_title_says_which_turn_enter_queues_for() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.start_turn();
    app.composer.set_input("hello");
    assert!(rendered(&mut app, 80, 12).contains("Enter queues next turn"));

    app.attached = true;
    assert!(rendered(&mut app, 80, 12).contains("Enter sends guidance"));
}

#[tokio::test]
async fn footer_shows_runtime_and_session_status() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    let session_id = app.info.session_id.clone();

    let rows = screen_rows(&mut app, 160, MIN_TERMINAL_HEIGHT);
    let content = rows.last().expect("footer row");

    assert!(
        content.contains("gpt-alpha"),
        "last row must show the model: {rows:?}"
    );
    assert!(content.contains("default"), "{content}");
    assert!(
        content.contains("bash disabled · sandbox unavailable"),
        "{content}"
    );
    assert!(content.contains("tokens 0/0"), "{content}");
    assert!(footer_text(&app).contains(&session_id));

    let narrow_rows = screen_rows(&mut app, MIN_TERMINAL_WIDTH, MIN_TERMINAL_HEIGHT);
    let narrow = narrow_rows.last().expect("narrow footer row");
    assert!(narrow.contains("gpt-alpha"), "{narrow}");
    assert!(narrow.contains("project "), "{narrow}");
    assert!(narrow.contains("ctx —"), "{narrow}");
    assert!(!narrow.contains("tokens"), "{narrow}");
}
