//! Row budget of the Chat shell, the feature panel geometry and when a
//! transcript drag selection is dropped.
//!
//! Every frame here is 40 columns wide unless stated: the 38-column content
//! area always needs a two-row footer, so the fixed rows are the transcript
//! row, the blank gap and two footer rows, and the composer keeps 3 rows.
//! Rows are asserted by position, from the top.

use otto_subagent::tasks::{Task, TaskStatus};
use otto_transcript::{PlanStatus, PlanStep};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use super::*;
use crate::tui::selection::DragPhase;

async fn app_fixture() -> (tempfile::TempDir, tempfile::TempDir, App) {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&crate::tui::app::Backend::Local(&controller));
    // The footer shows the workspace name; a random directory name could
    // spell text the assertions look for.
    app.info.workspace = "/work/sample".into();
    (workspace, sessions, app)
}

fn drawn(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal.draw(|frame| draw(frame, app)).expect("draw");
    terminal.backend().buffer().clone()
}

/// Rows as text without the one-column side margin, trailing spaces trimmed.
fn rows(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let buffer = drawn(app, width, height);
    (0..height)
        .map(|y| {
            (SIDE_MARGIN..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// A queued task without a creation time: its row does not depend on the clock.
fn queued(id: &str) -> Task {
    Task {
        id: id.into(),
        name: "review".into(),
        description: "check".into(),
        status: TaskStatus::Queued,
        ..Task::default()
    }
}

const TASK_ROW: &str = "○ t1   review ? in:     - out:     -";

fn plan(app: &mut App) {
    app.info.plan = vec![PlanStep {
        text: "build".into(),
        status: PlanStatus::InProgress,
    }];
}

fn set_input(app: &mut App, text: &str) {
    app.input = text.chars().collect();
    app.cursor = app.input.len();
}

fn rule() -> String {
    "─".repeat(38)
}

fn open_help(app: &mut App) {
    let remote = std::sync::Arc::new(crate::tui::attach::Remote::offline(Vec::new()));
    let backend = crate::tui::app::Backend::Attach(&remote);
    app.dispatch_line(
        "/help",
        &backend,
        &tokio_util::sync::CancellationToken::new(),
    );
    assert!(app.has_surface());
}

#[tokio::test]
async fn the_fixed_rows_take_two_footer_rows_at_this_width() {
    let (_w, _s, app) = app_fixture().await;
    assert_eq!(Footer::new(&app).height(38), 2);
}

/// The plan line and every task get a panel row when there is room.
#[tokio::test]
async fn the_panel_has_a_row_for_the_plan_line_and_each_task() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("transcript");
    plan(&mut app);
    let rows_of = |app: &mut App| rows(app, 40, 20);

    // 13 transcript rows, the plan row, 3 composer rows, the gap, 2 footer rows.
    let only_plan = rows_of(&mut app);
    assert_eq!(only_plan[0], "✻ transcript");
    assert!(
        only_plan[1..13].iter().all(String::is_empty),
        "{only_plan:?}"
    );
    assert_eq!(only_plan[13], "Plan 0/1 · build");
    assert_eq!(only_plan[15], "❯");
    assert_eq!(only_plan[16], rule());
    assert_eq!(only_plan[17], "");

    app.tasks = vec![queued("t1"), queued("t2")];
    // 11 transcript rows, then the plan row and the two task rows.
    let with_tasks = rows_of(&mut app);
    assert_eq!(with_tasks[0], "✻ transcript");
    assert!(
        with_tasks[1..11].iter().all(String::is_empty),
        "{with_tasks:?}"
    );
    assert_eq!(with_tasks[11], "Plan 0/1 · build");
    assert!(with_tasks[12].starts_with(TASK_ROW), "{with_tasks:?}");
    assert!(
        with_tasks[13].starts_with(&TASK_ROW.replace("t1", "t2")),
        "{with_tasks:?}"
    );
    assert_eq!(with_tasks[15], "❯");
    assert_eq!(with_tasks[16], rule());
    assert_eq!(with_tasks[17], "");
}

/// The command list takes every row the other parts leave, keeping the
/// transcript's one row: 20 rows minus the panel (2), banner (2), composer
/// (3), transcript row and gap (2) and footer (2) leave 9.
#[tokio::test]
async fn suggestions_take_the_rows_left_by_panel_banner_composer_and_footer() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("transcript");
    plan(&mut app);
    app.tasks = vec![queued("t1")];
    app.show_composer_notice("first\nsecond");
    set_input(&mut app, "/");
    assert!(app.suggestions().len() > 9);

    let rows = rows(&mut app, 40, 20);
    assert_eq!(rows[0], "✻ transcript");
    assert_eq!(rows[1], "Plan 0/1 · build");
    assert!(rows[2].starts_with(TASK_ROW), "{rows:?}");
    for row in &rows[3..12] {
        assert!(row.starts_with('/'), "{rows:?}");
    }
    assert_eq!(rows[12], "◆ UPDATED  first");
    assert_eq!(rows[13], "◆ UPDATED  second");
    assert_eq!(rows[15], "❯ /");
    assert_eq!(rows[16], rule());
    assert_eq!(rows[17], "");
}

/// With a tall banner the command list gets only the 4 rows left; the
/// banner keeps all 9 of its rows.
#[tokio::test]
async fn suggestions_do_not_take_rows_from_a_tall_banner() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("transcript");
    let notice: Vec<String> = (0..9).map(|i| format!("n{i}")).collect();
    app.show_composer_notice(&notice.join("\n"));
    set_input(&mut app, "/");
    assert!(app.suggestions().len() > 8);

    let rows = rows(&mut app, 40, 20);
    assert_eq!(rows[0], "✻ transcript");
    for row in &rows[1..5] {
        assert!(row.starts_with('/'), "{rows:?}");
    }
    for (index, row) in rows[5..14].iter().enumerate() {
        assert_eq!(row, &format!("◆ UPDATED  n{index}"), "{rows:?}");
    }
    assert_eq!(rows[15], "❯ /");
    assert_eq!(rows[16], rule());
}

/// The same budget with a one-row footer: at 100x19 the command list gets
/// the 4 rows that the 9 banner rows, the 3 composer rows, the transcript
/// row, the gap and the single footer row leave.
#[tokio::test]
async fn suggestions_take_the_rows_left_by_a_one_row_footer() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("transcript");
    let notice: Vec<String> = (0..9).map(|i| format!("n{i}")).collect();
    app.show_composer_notice(&notice.join("\n"));
    set_input(&mut app, "/");
    assert!(app.suggestions().len() > 5);
    assert_eq!(Footer::new(&app).height(98), 1);

    let rows = rows(&mut app, 100, 19);
    assert_eq!(rows[0], "✻ transcript");
    for row in &rows[1..5] {
        assert!(row.starts_with('/'), "{rows:?}");
    }
    for (index, row) in rows[5..14].iter().enumerate() {
        assert_eq!(row, &format!("◆ UPDATED  n{index}"), "{rows:?}");
    }
    assert_eq!(rows[15], "❯ /");
    assert_eq!(rows[16], "─".repeat(98));
    assert_eq!(rows[17], "");
    assert!(!rows[18].is_empty(), "{rows:?}");
}

/// At 40x8 the banner may use the one row the transcript row, the 3
/// composer rows, the gap and the two footer rows leave.
#[tokio::test]
async fn the_banner_gets_only_the_rows_the_fixed_parts_leave() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("transcript");
    app.show_composer_notice("n0\nn1\nn2");

    let rows = rows(&mut app, 40, 8);
    assert_eq!(rows[0], "✻ transcript");
    assert_eq!(rows[1], "◆ UPDATED  n0");
    assert!(rows[2].contains("Enter "), "{rows:?}");
    assert_eq!(rows[3], "❯");
    assert_eq!(rows[4], rule());
    assert_eq!(rows[5], "");
}

/// When the draft fills the space the panel is dropped first: a 10-row
/// composer leaves no row for the two queued tasks.
#[tokio::test]
async fn a_draft_that_fills_the_space_leaves_no_panel_row() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("transcript");
    app.tasks = vec![queued("t1"), queued("t2")];
    let draft: Vec<String> = (1..=8).map(|i| format!("l{i}")).collect();
    set_input(&mut app, &draft.join("\n"));

    let rows = rows(&mut app, 40, 14);
    assert_eq!(rows[0], "✻ transcript");
    assert!(rows[1].contains("Enter "), "{rows:?}");
    assert_eq!(rows[2], "❯ l1");
    for (index, row) in rows[3..10].iter().enumerate() {
        assert_eq!(row, &format!("  l{}", index + 2), "{rows:?}");
    }
    assert_eq!(rows[10], rule());
    assert_eq!(rows[11], "");
    assert!(!rows.iter().any(|row| row.starts_with("○ ")), "{rows:?}");
}

/// A feature panel is centered: 88 columns (the terminal width less 4, at
/// most 88) by 16 rows (7/10 of the height, at least 8, at most the height
/// less 2), on a black background with a cyan rounded border.
#[tokio::test]
async fn a_feature_panel_is_centered_with_its_documented_size() {
    let (_w, _s, mut app) = app_fixture().await;
    open_help(&mut app);

    let buffer = drawn(&mut app, 100, 24);
    for ((x, y), corner) in [
        ((6, 4), "╭"),
        ((93, 4), "╮"),
        ((6, 19), "╰"),
        ((93, 19), "╯"),
    ] {
        assert_eq!(buffer[(x, y)].symbol(), corner, "({x}, {y})");
        assert_eq!(buffer[(x, y)].bg, Color::Black, "({x}, {y})");
        assert_eq!(buffer[(x, y)].fg, Color::Cyan, "({x}, {y})");
    }
    for (x, y) in [(5, 4), (94, 4), (6, 3), (6, 20)] {
        assert!(!"╭╮╰╯│─".contains(buffer[(x, y)].symbol()), "({x}, {y})");
    }
}

/// Below the minimum width only the resize message is drawn, even with a
/// feature panel open.
#[tokio::test]
async fn too_narrow_a_terminal_draws_no_feature_panel() {
    let (_w, _s, mut app) = app_fixture().await;
    open_help(&mut app);

    let rows = rows(&mut app, MIN_TERMINAL_WIDTH - 1, 20);
    assert!(rows[0].contains("too small"), "{rows:?}");
    assert!(rows[1..].iter().all(String::is_empty), "{rows:?}");
}

/// Starts a drag on the first transcript cell of the last drawn frame.
fn start_drag(app: &mut App) {
    let area = app.transcript_selection.area();
    assert!(
        app.transcript_selection
            .apply(DragPhase::Start, area.x, area.y)
    );
    assert!(app.transcript_selection.active());
}

/// A drag survives a redraw of the Chat screen at the same size, including
/// exactly the minimum size, and is dropped when the terminal becomes too
/// narrow or too short.
#[tokio::test]
async fn a_drag_is_dropped_only_below_the_minimum_size() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("hello");
    let (width, height) = (MIN_TERMINAL_WIDTH, MIN_TERMINAL_HEIGHT);
    drawn(&mut app, width, height);

    start_drag(&mut app);
    drawn(&mut app, width, height);
    assert!(app.transcript_selection.active(), "at the minimum size");

    drawn(&mut app, width - 1, height);
    assert!(!app.transcript_selection.active(), "one column too narrow");

    start_drag(&mut app);
    drawn(&mut app, width, height - 1);
    assert!(!app.transcript_selection.active(), "one row too short");
}

#[tokio::test]
async fn a_drag_is_dropped_when_a_feature_panel_opens() {
    let (_w, _s, mut app) = app_fixture().await;
    app.push_system("hello");
    drawn(&mut app, 80, 20);
    start_drag(&mut app);
    drawn(&mut app, 80, 20);
    assert!(app.transcript_selection.active());

    open_help(&mut app);
    drawn(&mut app, 80, 20);
    assert!(!app.transcript_selection.active());
}
