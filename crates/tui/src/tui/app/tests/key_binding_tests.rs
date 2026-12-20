//! Tests for the key bindings of `App::handle_key`, `scroll_wheel` and
//! `handle_scroll_key` (`app/keys.rs`), as listed in the TUI keys table of
//! docs/manual/interactive-use.md, and for `/skill set` completions.

use super::*;
use crossterm::event::KeyModifiers;

fn key(app: &mut App, remote: &Remote, code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
    app.handle_key(
        KeyEvent::new(code, modifiers),
        &Backend::Attach(remote),
        &CancellationToken::new(),
    )
}

fn ctrl_c(app: &mut App, remote: &Remote) -> Option<Action> {
    key(app, remote, KeyCode::Char('c'), KeyModifiers::CONTROL)
}

fn input(app: &App) -> String {
    app.composer.input.iter().collect()
}

#[test]
fn f5_closes_an_open_session_inspector() {
    let (mut app, remote) = super::app();
    press(&mut app, &remote, KeyCode::F(5));
    assert_eq!(app.surfaces.top().unwrap().model.key(), "session-inspector");
    press(&mut app, &remote, KeyCode::F(5));
    assert!(!app.has_surface());
}

/// Idle Ctrl+C clears the draft and arms exit; a second press within one
/// second quits.
#[test]
fn a_second_idle_ctrl_c_within_one_second_exits() {
    let (mut app, remote) = super::app();
    app.composer.set_input("draft");
    assert_eq!(ctrl_c(&mut app, &remote), None);
    assert_eq!(input(&app), "");
    assert_eq!(app.status.as_deref(), Some("press Ctrl+C again to exit"));
    assert_eq!(ctrl_c(&mut app, &remote), Some(Action::Exit));
}

#[test]
fn an_idle_ctrl_c_after_the_window_arms_exit_again() {
    let (mut app, remote) = super::app();
    let earlier = Instant::now()
        .checked_sub(Duration::from_secs(2))
        .expect("monotonic clock has run two seconds");
    app.ctrl_c_armed_at = Some(earlier);
    assert_eq!(ctrl_c(&mut app, &remote), None);
    assert!(app.ctrl_c_armed_at.is_some_and(|at| at > earlier));
    assert_eq!(app.status.as_deref(), Some("press Ctrl+C again to exit"));
}

/// Another key disarms exit and removes only the exit hint.
#[test]
fn another_key_disarms_exit_and_clears_only_the_exit_hint() {
    let (mut app, remote) = super::app();
    ctrl_c(&mut app, &remote);
    press(&mut app, &remote, KeyCode::Char('x'));
    assert_eq!(app.status, None);
    assert_eq!(app.ctrl_c_armed_at, None);
    assert_eq!(input(&app), "x");

    app.status = Some("another status".into());
    press(&mut app, &remote, KeyCode::Char('y'));
    assert_eq!(app.status.as_deref(), Some("another status"));
}

#[test]
fn tab_completes_the_selected_slash_command() {
    let (mut app, remote) = super::app();
    app.composer.set_input("/exi");
    press(&mut app, &remote, KeyCode::Tab);
    assert_eq!(input(&app), "/exit");
}

/// A selection index left past the end of a shorter list selects its last
/// suggestion.
#[test]
fn a_stale_suggestion_index_selects_the_last_suggestion() {
    let (mut app, remote) = super::app();
    app.composer.set_input("/exi");
    app.composer.suggestion = 99;
    press(&mut app, &remote, KeyCode::Tab);
    assert_eq!(input(&app), "/exit");
}

#[test]
fn enter_runs_the_highlighted_slash_command_suggestion() {
    let (mut app, remote) = super::app();
    app.composer.set_input("/exi");
    assert_eq!(
        key(&mut app, &remote, KeyCode::Enter, KeyModifiers::NONE),
        Some(Action::Exit)
    );
}

#[test]
fn shift_enter_inserts_a_newline_without_taking_the_suggestion() {
    let (mut app, remote) = super::app();
    app.composer.set_input("/exi");
    assert_eq!(
        key(&mut app, &remote, KeyCode::Enter, KeyModifiers::SHIFT),
        None
    );
    assert_eq!(input(&app), "/exi\n");
}

/// Up/Down select a slash-command suggestion and wrap at either end.
#[test]
fn up_and_down_move_the_suggestion_selection_and_wrap() {
    let (mut app, remote) = super::app();
    app.composer.set_input("/");
    let count = app.suggestions().len();
    assert!(count >= 3, "{count}");
    let mut selections = Vec::new();
    for code in [
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Up,
        KeyCode::Up,
        KeyCode::Up,
        KeyCode::Down,
    ] {
        press(&mut app, &remote, code);
        selections.push(app.composer.suggestion);
    }
    assert_eq!(selections, [1, 2, 1, 0, count - 1, 0]);
    assert_eq!(input(&app), "/");
}

/// While a recalled prompt is shown, Up/Down keep moving through the prompt
/// history even when the recalled prompt has suggestions.
#[test]
fn up_and_down_keep_recalling_prompts_over_suggestions() {
    let (mut app, remote) = super::app();
    app.composer.remember("/clear");
    app.composer.remember("/help");
    press(&mut app, &remote, KeyCode::Up);
    assert_eq!(input(&app), "/help");
    assert!(!app.suggestions().is_empty());
    press(&mut app, &remote, KeyCode::Up);
    assert_eq!(input(&app), "/clear");
    press(&mut app, &remote, KeyCode::Down);
    assert_eq!(input(&app), "/help");
}

#[test]
fn skill_set_completes_the_enabled_state() {
    let (mut app, _remote) = super::app();
    let completions = |app: &mut App, line: &str| {
        app.composer.set_input(line);
        app.suggestions()
            .into_iter()
            .map(|suggestion| (suggestion.replacement, suggestion.description))
            .collect::<Vec<_>>()
    };
    let state = |replacement: &str| (replacement.to_string(), "set skill state".to_string());
    assert_eq!(
        completions(&mut app, "/skill set rex "),
        [
            state("/skill set rex enabled"),
            state("/skill set rex disabled")
        ]
    );
    assert_eq!(
        completions(&mut app, "/skill set rex d"),
        [state("/skill set rex disabled")]
    );
}

/// Ctrl+Enter in the local TUI cancels the turn and puts the prompt first in
/// the queue, whenever a turn, a write or a queued input is waiting.
#[tokio::test]
async fn ctrl_enter_prioritizes_the_prompt_when_busy_or_queued() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let local = Backend::Local(&controller);
    let ctrl_enter = |app: &mut App| {
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            &local,
            &CancellationToken::new(),
        )
    };

    let mut app = App::new(&local);
    app.start_turn();
    app.composer.set_input("urgent");
    assert_eq!(ctrl_enter(&mut app), Some(Action::CancelTurn));
    assert_eq!(app.queued_input.text(), Some("urgent"));
    assert!(app.requests.is_empty(), "no guidance admission");

    let mut app = App::new(&local);
    app.queued_input.queue("/help".into(), None);
    app.composer.set_input("urgent");
    assert_eq!(ctrl_enter(&mut app), None);
    assert_eq!(app.queued_input.text(), Some("urgent"));
}

#[test]
fn esc_cancels_a_busy_turn_with_nothing_queued() {
    let (mut app, remote) = super::app();
    app.start_turn();
    assert_eq!(
        key(&mut app, &remote, KeyCode::Esc, KeyModifiers::NONE),
        Some(Action::CancelTurn)
    );
}

/// Ctrl+U withdraws what is queued even when no turn runs.
#[test]
fn ctrl_u_withdraws_queued_guidance_or_input_while_idle() {
    let (mut app, remote) = super::app();
    app.queued_steer = Some(steer(3, "use the other branch", Status::Queued));
    key(&mut app, &remote, KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert!(matches!(
        commands(&app).as_slice(),
        [
            Request::Command(backend::Command::WithdrawSteer(3)),
            Request::Command(backend::Command::SteeringState)
        ]
    ));

    let (mut app, remote) = super::app();
    app.queued_input.queue("/memory search vim".into(), None);
    key(&mut app, &remote, KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert!(!app.queued_input.is_queued());
}

#[test]
fn a_plain_u_is_typed_while_guidance_is_queued() {
    let (mut app, remote) = super::app();
    app.start_turn();
    app.queued_steer = Some(steer(3, "use the other branch", Status::Queued));
    press(&mut app, &remote, KeyCode::Char('u'));
    assert_eq!(input(&app), "u");
    assert!(commands(&app).is_empty());
    assert!(app.recalling_steer.is_none());
}

#[test]
fn queued_actions_are_reported_until_taken() {
    let (mut app, _remote) = super::app();
    assert!(!app.has_actions());
    app.queue_action(Action::Exit);
    assert!(app.has_actions());
    assert_eq!(app.next_action(), Some(Action::Exit));
    assert!(!app.has_actions());
}

#[test]
fn arrow_scroll_keys_move_the_transcript_one_row() {
    let (mut app, _remote) = super::app();
    app.max_scroll = 10;
    let up = KeyEvent::new(KeyCode::Up, KeyModifiers::NONE);
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    assert!(app.handle_scroll_key(&up));
    assert_eq!(app.scroll, Some(9));
    assert!(app.handle_scroll_key(&up));
    assert_eq!(app.scroll, Some(8));
    assert!(app.handle_scroll_key(&down));
    assert_eq!(app.scroll, Some(9));
}

fn observer_snapshot(text: &str) -> otto_subagent::tasks::observed::ObserverSnapshot {
    use otto_subagent::tasks::observed::{
        ObserverEntry, ObserverEntryKind, ObserverSnapshot, ObserverTask,
    };
    ObserverSnapshot {
        tasks: vec![ObserverTask {
            row: otto_subagent::record::TaskRow {
                task_id: "child".into(),
                description: "child task".into(),
                status: "running".into(),
                ..Default::default()
            },
            entries: vec![ObserverEntry {
                kind: ObserverEntryKind::Assistant,
                text: text.into(),
                ..Default::default()
            }],
            missing: false,
        }],
        ..Default::default()
    }
}

fn observer_screen(app: &mut App) -> String {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 12)).unwrap();
    terminal
        .draw(|frame| app.observer.draw(frame, frame.area(), true))
        .unwrap();
    let buffer = terminal.backend().buffer();
    buffer.content.iter().map(|cell| cell.symbol()).collect()
}

/// On the sub-agent page, wheel up pins the focused pane, so new output no
/// longer scrolls it; a pane that was not scrolled follows its output.
#[test]
fn wheel_up_on_the_observer_stops_following_new_output() {
    let lines = (0..50)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let grown = format!("{lines}\n\nnew streaming line");
    for wheel_up in [false, true] {
        let (mut app, _remote) = super::app();
        app.screen = Screen::Observer;
        app.observer.snapshot(observer_snapshot(&lines));
        observer_screen(&mut app);
        if wheel_up {
            app.scroll_wheel(true);
        }
        app.observer.snapshot(observer_snapshot(&grown));
        let screen = observer_screen(&mut app);
        assert_eq!(
            screen.contains("new streaming line"),
            !wheel_up,
            "wheel up: {wheel_up}"
        );
    }
}
