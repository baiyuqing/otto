//! Tests for the colors of the footer row: pills, context bar and flagged fields.

use super::*;
use otto_runtime::sandbox::info::SandboxMode;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use ratatui::widgets::Widget;

fn footer_buffer(app: &App, width: u16) -> Buffer {
    let area = Rect::new(0, 0, width, 1);
    let mut buffer = Buffer::empty(area);
    footer::Footer::new(app).render(area, &mut buffer);
    buffer
}

fn row_text(buffer: &Buffer) -> String {
    (0..buffer.area.width)
        .filter_map(|x| buffer.cell((x, 0)))
        .map(|cell| cell.symbol())
        .collect()
}

/// The style of the first cell of `needle` in the row. Every glyph in the
/// footer is one column wide, so a character index is a column.
fn style_of(buffer: &Buffer, needle: &str) -> ratatui::buffer::Cell {
    let row = row_text(buffer);
    let byte = row
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} in {row:?}"));
    let column = row[..byte].chars().count() as u16;
    buffer.cell((column, 0)).expect("cell").clone()
}

async fn app_with_context(input: i64) -> (tempfile::TempDir, tempfile::TempDir, App) {
    let (workspace, sessions, mut app) = app_fixture().await;
    app.info.workspace = "/Users/user/projects/sample".into();
    app.info.model = "model-x".into();
    app.info.context_input_tokens_present = true;
    app.info.context_input_tokens = input;
    app.info.context_window = 1000;
    (workspace, sessions, app)
}

#[tokio::test]
async fn project_and_model_are_pills_and_the_row_starts_with_the_first_pill() {
    let (_w, _s, app) = app_with_context(500).await;
    let buffer = footer_buffer(&app, 120);

    assert!(
        row_text(&buffer).starts_with(" sample   model-x "),
        "{}",
        row_text(&buffer)
    );
    let project = style_of(&buffer, "sample");
    assert_eq!(project.bg, Color::Rgb(19, 78, 74));
    assert_eq!(project.fg, Color::Rgb(153, 246, 228));
    let model = style_of(&buffer, "model-x");
    assert_eq!(model.bg, Color::Rgb(46, 16, 101));
    assert_eq!(model.fg, Color::Rgb(221, 214, 254));
    // Padding belongs to the pill; the separator between pills does not.
    assert_eq!(buffer.cell((0, 0)).unwrap().bg, Color::Rgb(19, 78, 74));
    assert_eq!(style_of(&buffer, "  model-x").bg, Color::Reset);
}

#[tokio::test]
async fn the_warning_pill_appears_only_with_a_warning() {
    let (_w, _s, mut app) = app_with_context(500).await;
    let plain = footer_buffer(&app, 120);
    assert_eq!(plain.cell((0, 0)).unwrap().bg, Color::Rgb(19, 78, 74));

    app.status = Some("Disconnected".into());
    let buffer = footer_buffer(&app, 120);
    assert!(
        row_text(&buffer).starts_with(" Disconnected   sample"),
        "{}",
        row_text(&buffer)
    );
    let warning = style_of(&buffer, "Disconnected");
    assert_eq!(warning.bg, Color::Rgb(120, 53, 15));
    assert_eq!(warning.fg, Color::Rgb(253, 230, 138));
}

#[tokio::test]
async fn the_context_bar_fills_by_share_and_colors_by_level() {
    for (input, filled, color) in [
        (0, 0, Color::Green),
        (500, 4, Color::Green),
        (690, 6, Color::Green),
        (750, 6, Color::Yellow),
        (950, 8, Color::Red),
        (5000, 8, Color::Red),
    ] {
        let (_w, _s, app) = app_with_context(input).await;
        let buffer = footer_buffer(&app, 120);
        let row = row_text(&buffer);
        let bar = format!("{}{}", "▰".repeat(filled), "▱".repeat(8 - filled));
        assert!(row.contains(&bar), "{input}: {row}");
        let percent = style_of(&buffer, "%");
        assert_eq!(percent.fg, color, "{input}");
        if filled > 0 {
            assert_eq!(style_of(&buffer, "▰").fg, color, "{input}");
        }
        if filled < 8 {
            let empty = style_of(&buffer, "▱");
            assert!(empty.modifier.contains(Modifier::DIM), "{input}");
            assert_eq!(empty.fg, Color::Reset);
        }
    }
}

#[tokio::test]
async fn the_level_thresholds_are_70_and_90_percent() {
    for (input, color) in [
        (699, Color::Green),
        (700, Color::Yellow),
        (899, Color::Yellow),
        (900, Color::Red),
    ] {
        let (_w, _s, app) = app_with_context(input).await;
        assert_eq!(
            style_of(&footer_buffer(&app, 120), "%").fg,
            color,
            "{input}"
        );
    }
}

#[tokio::test]
async fn pending_and_unknown_context_show_an_empty_dim_bar() {
    let (_w, _s, mut app) = app_with_context(500).await;
    app.info.context_input_tokens_pending = true;
    let pending = footer_buffer(&app, 120);
    assert!(
        row_text(&pending).contains("Context pending/1k ▱▱▱▱▱▱▱▱"),
        "{}",
        row_text(&pending)
    );
    assert!(
        style_of(&pending, "pending")
            .modifier
            .contains(Modifier::DIM)
    );
    assert!(!row_text(&pending).contains('▰'));

    app.info.context_input_tokens_pending = false;
    app.info.context_input_tokens_present = false;
    let unknown = footer_buffer(&app, 120);
    assert!(
        row_text(&unknown).contains("Context —/1k ▱▱▱▱▱▱▱▱"),
        "{}",
        row_text(&unknown)
    );
    assert!(style_of(&unknown, "—").modifier.contains(Modifier::DIM));
    assert!(!row_text(&unknown).contains('▰'));
}

#[tokio::test]
async fn yolo_is_red_and_bold_while_auto_is_dim() {
    use otto_core::approval::ApprovalMode;
    let (_w, _s, mut app) = app_with_context(500).await;
    app.info.approval_mode = ApprovalMode::Auto;
    let auto = style_of(&footer_buffer(&app, 160), "AUTO");
    assert!(auto.modifier.contains(Modifier::DIM));
    assert_eq!(auto.fg, Color::Reset);

    app.info.approval_mode = ApprovalMode::Yolo;
    let yolo = style_of(&footer_buffer(&app, 160), "YOLO");
    assert_eq!(yolo.fg, Color::Red);
    assert!(yolo.modifier.contains(Modifier::BOLD));
    assert!(!yolo.modifier.contains(Modifier::DIM));
}

#[tokio::test]
async fn an_unsandboxed_bash_is_red() {
    let (_w, _s, mut app) = app_with_context(500).await;
    for mode in [SandboxMode::Off, SandboxMode::Unavailable] {
        app.info.sandbox.mode = mode;
        let buffer = footer_buffer(&app, 200);
        let summary = app.info.sandbox.status_summary();
        assert_eq!(style_of(&buffer, summary).fg, Color::Red, "{mode:?}");
    }
    app.info.sandbox.mode = SandboxMode::Seatbelt;
    app.info.sandbox.bash_available = true;
    app.info.sandbox.network = otto_runtime::sandbox::info::SandboxNetwork::Denied;
    let buffer = footer_buffer(&app, 200);
    let sandbox = style_of(&buffer, "sb · write · no-net");
    assert_eq!(sandbox.fg, Color::Reset);
    assert!(sandbox.modifier.contains(Modifier::DIM));
}

#[tokio::test]
async fn no_colored_cell_is_dimmed() {
    let (_w, _s, mut app) = app_with_context(950).await;
    app.status = Some("Disconnected".into());
    let buffer = footer_buffer(&app, 200);
    for x in 0..buffer.area.width {
        let cell = buffer.cell((x, 0)).unwrap();
        let colored = cell.fg != Color::Reset || cell.bg != Color::Reset;
        assert!(
            !(colored && cell.modifier.contains(Modifier::DIM)),
            "column {x} {:?}",
            cell.symbol()
        );
    }
}

#[tokio::test]
async fn at_the_minimum_width_context_comes_first_and_no_optional_field_is_cut() {
    let (_w, _s, app) = app_with_context(500).await;
    let width = MIN_TERMINAL_WIDTH;
    let row = row_text(&footer_buffer(&app, width));
    assert!(row.contains("Context 500/1k 50.0%"), "{row}");
    assert!(row.contains("model-x"), "{row}");
    assert!(!row.contains(" |"), "{row}");
    assert!(!row.contains("bash") && !row.contains("tokens"), "{row}");
    assert!(!row.contains("/session ·"), "{row}");
}

#[tokio::test]
async fn context_label_count_window_and_percentage_survive_small_widths() {
    let (_w, _s, mut app) = app_with_context(26_700).await;
    app.info.context_window = 500_000;
    for width in [30, 50, 80, 120, 240] {
        let row = row_text(&footer_buffer(&app, width));
        assert!(row.contains("Context 26.7k/500k 5.3%"), "{width}: {row}");
        assert!(!row.contains("recorded"), "{row}");
        assert!(!row.contains("cached"), "{row}");
    }
    app.info.context_window = 0;
    let row = row_text(&footer_buffer(&app, 120));
    assert!(row.contains("Context —/—"), "{row}");
    assert!(!row.contains("5.3%"), "{row}");
}
