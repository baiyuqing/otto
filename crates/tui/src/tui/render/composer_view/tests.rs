//! The banner rows above the composer, caret wrapping by display width, the
//! Enter hint of an image draft, and a draft box too small for a draft row.

use super::*;
use crate::tui::app::Backend;
use crate::tui::backend::{Completion, Reply};
use otto_controller::Controller;
use tokio_util::sync::CancellationToken;

async fn app_fixture() -> (tempfile::TempDir, tempfile::TempDir, App) {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let app = App::new(&Backend::Local(&controller));
    (workspace, sessions, app)
}

fn texts(lines: &[Line<'_>]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn the_new_messages_row_needs_new_output_and_a_scrolled_view() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    let row = "◆ NEW MESSAGES BELOW · Ctrl+End to jump to bottom";
    for (new_messages, scroll, expected) in [
        (true, Some(3), vec![row.to_string()]),
        (true, None, Vec::new()),
        (false, Some(3), Vec::new()),
    ] {
        app.new_messages = new_messages;
        app.scroll = scroll;
        assert_eq!(
            texts(&composer_banner_lines(&app, 60, 6)),
            expected,
            "new_messages={new_messages} scroll={scroll:?}"
        );
    }
}

#[tokio::test]
async fn pinned_rows_get_only_the_rows_the_notices_leave() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.show_composer_notice("模型已切换");
    for index in 1..=3 {
        app.queued_input
            .queue(format!("第{index}条"), Some(format!("in-{index}")));
    }
    // Three rows: the notice, then two of the three queued inputs' rows. Two
    // rows are too few for the queue header and several items.
    assert_eq!(
        texts(&composer_banner_lines(&app, 60, 3)),
        ["◆ UPDATED  模型已切换", "[in-1] 第1条", "+2 more"]
    );
}

#[test]
fn the_caret_wraps_only_when_its_column_would_pass_the_width() {
    let wide: Vec<char> = "猫猫".chars().collect();
    // Two CJK characters take four columns; at width 5 the caret fits after them.
    assert_eq!(
        composer_lines(&wide, 2, 5),
        (vec!["猫猫".to_string()], 0, 4)
    );
    // At width 4 the row is full and the caret starts the next row.
    assert_eq!(
        composer_lines(&wide, 2, 4),
        (vec!["猫猫".to_string(), String::new()], 1, 0)
    );
}

#[tokio::test]
async fn an_image_draft_is_kept_by_enter_while_the_session_is_disconnected() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.draft_images
        .push(otto_core::model::Block::image("iVBORw0KGgo=", "image/png"));
    assert_eq!(composer_title(&app).0, "Enter sends · Esc no action");
    app.connected = false;
    assert_eq!(
        composer_title(&app).0,
        "Enter keeps image draft · Esc no action"
    );
}

/// A connected, idle local app with one image in the draft and nothing
/// pending, and its controller.
async fn idle_image_draft() -> (tempfile::TempDir, Controller, App) {
    let root = tempfile::tempdir().expect("root");
    let controller =
        otto_controller::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let mut app = App::new(&Backend::Local(&controller));
    app.draft_images
        .push(otto_core::model::Block::image("iVBORw0KGgo=", "image/png"));
    assert!(app.connected && !app.busy());
    assert_eq!(composer_title(&app).0, "Enter sends · Esc no action");
    (root, controller, app)
}

#[tokio::test]
async fn an_image_draft_is_kept_by_enter_while_a_write_is_outstanding() {
    let (_root, controller, mut app) = idle_image_draft().await;
    // `/rename <name>` sends a rename command; it stays a write until its completion.
    let backend = Backend::Local(&controller);
    assert_eq!(
        app.dispatch_line("/rename 新名字", &backend, &CancellationToken::new()),
        None
    );
    assert!(app.has_writes());
    assert!(!app.busy() && !app.queued_input.is_queued() && app.queued_steer.is_none());
    assert_eq!(
        composer_title(&app).0,
        "Enter keeps image draft · Esc no action"
    );
}

#[tokio::test]
async fn an_image_draft_is_kept_by_enter_while_an_input_is_queued() {
    let (_root, _controller, mut app) = idle_image_draft().await;
    app.queued_input.queue("下一轮".into(), None);
    assert!(!app.busy() && !app.has_writes() && app.queued_steer.is_none());
    assert_eq!(
        composer_title(&app).0,
        "Enter keeps image draft · Esc no action"
    );
}

#[tokio::test]
async fn an_image_draft_is_kept_by_enter_while_guidance_is_queued() {
    let (_root, _controller, mut app) = idle_image_draft().await;
    // A steering read can report queued guidance while this terminal is idle,
    // for example guidance that another client of the session submitted.
    let ticket = app.refresh_steering();
    app.apply_completion(Completion {
        ticket,
        mutation: true,
        result: Ok(Reply::Steering(vec![otto_agent::steering::Message {
            input_provenance: None,
            id: 1,
            text: "另一个终端的引导".into(),
            status: otto_agent::steering::Status::Queued,
            input_id: String::new(),
        }])),
    });
    assert!(app.queued_steer.is_some());
    assert!(!app.busy() && !app.has_writes() && !app.queued_input.is_queued());
    assert_eq!(
        composer_title(&app).0,
        "Enter keeps image draft · Esc no action"
    );
}

/// Draws a composer holding `猫a` with the caret at its end into an area of
/// `width` x `height` cells.
fn draw(width: u16, height: u16) -> (Vec<String>, Option<Position>) {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    let input: Vec<char> = "猫a".chars().collect();
    let mut caret = None;
    ComposerView {
        input: &input,
        cursor: input.len(),
        title: String::new(),
        title_style: Style::default(),
    }
    .render(area, &mut buffer, &mut caret);
    let rows = (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer.cell((x, y)).map_or("", |cell| cell.symbol()))
                .collect()
        })
        .collect();
    (rows, caret)
}

#[test]
fn a_box_with_a_draft_row_draws_the_marker_and_reports_the_caret() {
    let (rows, caret) = draw(10, 3);
    assert_eq!(rows, ["──────────", "❯ 猫 a     ", "──────────"]);
    // Gutter (2) plus `猫` (2) and `a` (1).
    assert_eq!(caret, Some(Position::new(5, 1)));
}

#[test]
fn a_box_without_a_draft_row_draws_only_the_rules_and_no_caret() {
    let (rows, caret) = draw(10, 2);
    assert_eq!(rows, ["──────────", "──────────"]);
    assert_eq!(caret, None);
}

#[test]
fn a_box_no_wider_than_the_gutter_draws_no_draft_and_no_caret() {
    let (rows, caret) = draw(2, 3);
    assert_eq!(rows, ["──", "  ", "──"]);
    assert_eq!(caret, None);
}
