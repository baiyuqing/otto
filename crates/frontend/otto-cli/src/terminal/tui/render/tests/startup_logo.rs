//! Tests for the start screen drawn while the transcript is empty.

use super::*;
use crate::terminal::cli::wordmark::{INDENT, ROWS, WIDTH};
use crate::terminal::tui::render::startup_logo::{fit_left, gradient_color, shorten_home};
use ratatui::buffer::Buffer;

fn draw_start_screen(app: &mut App, width: u16) -> Buffer {
    let backend = TestBackend::new(width, 4);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw_transcript(frame, app, Rect::new(0, 0, width, 4)))
        .expect("draw");
    terminal.backend().buffer().clone()
}

fn row_text(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .filter_map(|x| buffer.cell((x, y)))
        .map(|cell| cell.symbol())
        .collect()
}

#[tokio::test]
async fn wide_start_screen_shows_version_workspace_and_hint_beside_the_wordmark() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.info.workspace = "/Users/user/projects/sample".into();

    let buffer = draw_start_screen(&mut app, 80);
    let rows: Vec<String> = (0..4).map(|y| row_text(&buffer, y)).collect();

    let info_column = INDENT.len() + WIDTH + 4;
    for (row, wordmark) in rows.iter().zip(ROWS) {
        assert!(row.starts_with(&format!("{INDENT}{wordmark}")), "{row:?}");
    }
    assert!(
        rows[0][INDENT.len() + WIDTH..].trim().is_empty(),
        "{rows:?}"
    );
    let beside = |y: usize| rows[y].chars().skip(info_column).collect::<String>();
    assert_eq!(
        beside(1).trim_end(),
        format!("otto  {}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(beside(2).trim_end(), "/Users/user/projects/sample");
    assert_eq!(beside(3).trim_end(), "? for help · /exit to quit");
    assert!(
        rows[3].starts_with(&format!("{INDENT}{}", ROWS[3])),
        "{rows:?}"
    );
}

#[tokio::test]
async fn start_screen_at_the_minimum_width_draws_only_the_wordmark() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.info.workspace = "/Users/user/projects/sample".into();
    let width = 40u16;

    let buffer = draw_start_screen(&mut app, width);

    for (y, wordmark) in ROWS.iter().enumerate() {
        let row = row_text(&buffer, y as u16);
        assert_eq!(row.trim_end(), format!("{INDENT}{wordmark}").trim_end());
        assert!(unicode_width::UnicodeWidthStr::width(row.as_str()) <= width as usize);
    }
    let screen: String = (0..4).map(|y| row_text(&buffer, y)).collect();
    assert!(
        !screen.contains("help") && !screen.contains("otto "),
        "{screen}"
    );
}

#[tokio::test]
async fn info_column_appears_exactly_when_the_hint_fits() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    let needed = (INDENT.len() + WIDTH + 4 + "? for help · /exit to quit".chars().count()) as u16;

    let wide = draw_start_screen(&mut app, needed);
    let narrow = draw_start_screen(&mut app, needed - 1);

    assert!(row_text(&wide, 3).contains("/exit to quit"));
    assert!(!row_text(&narrow, 3).contains("help"));
}

#[tokio::test]
async fn first_and_last_wordmark_columns_carry_the_gradient_end_colors() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    let buffer = draw_start_screen(&mut app, 80);
    let fg = |x: usize, y: u16| buffer.cell((x as u16, y)).expect("cell").fg;

    // Row 1 starts with `▄` at wordmark column 0 and ends with `▄` at column 24.
    assert_eq!(fg(INDENT.len(), 1), Color::Rgb(45, 212, 191));
    assert_eq!(fg(INDENT.len() + WIDTH - 1, 1), Color::Rgb(167, 139, 250));
    assert_eq!(fg(INDENT.len() + 7, 1), gradient_color(7));
    assert_eq!(gradient_color(0), Color::Rgb(45, 212, 191));
    assert_eq!(gradient_color(24), Color::Rgb(167, 139, 250));
    assert_eq!(gradient_color(12), Color::Rgb(96, 165, 250));
    // Between the stops the channels change monotonically.
    assert_eq!(gradient_color(6), Color::Rgb(71, 189, 221));
}

#[test]
fn the_home_directory_prefix_becomes_a_tilde_only_at_a_path_boundary() {
    let home = Some("/Users/user");
    assert_eq!(shorten_home("/Users/user", home), "~");
    assert_eq!(
        shorten_home("/Users/user/projects/sample", home),
        "~/projects/sample"
    );
    assert_eq!(
        shorten_home("/Users/user2/projects", home),
        "/Users/user2/projects"
    );
    assert_eq!(shorten_home("/srv/sample", home), "/srv/sample");
    assert_eq!(shorten_home("/srv/sample", None), "/srv/sample");
    assert_eq!(shorten_home("/Users/user/a", Some("")), "/Users/user/a");
    assert_eq!(shorten_home("", home), "");
}

#[test]
fn the_workspace_path_cannot_carry_control_characters() {
    assert_eq!(shorten_home("/srv/a\x1b[31mb", None), "/srv/a\\x1b[31mb");
}

#[test]
fn a_long_workspace_is_cut_from_the_left_and_keeps_the_project_directory() {
    let path = "~/projects/a-very-long-directory-name/sample";
    let fitted = fit_left(path, 20);

    assert_eq!(fitted, "…rectory-name/sample");
    assert!(unicode_width::UnicodeWidthStr::width(fitted.as_str()) <= 20);
    assert_eq!(fit_left(path, path.len()), path);
    assert_eq!(fit_left("/srv/sample", 11), "/srv/sample");
    assert_eq!(fit_left("/srv/sample", 10), "…rv/sample");
}
