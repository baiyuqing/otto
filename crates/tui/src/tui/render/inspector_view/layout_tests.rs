//! Session Inspector framing (crates/tui/README.md, "Context inspection"): the
//! section-estimate bar, legend and total, and the split detail preview from
//! 100 inner columns.
use super::draw;
use crate::tui::interaction::{InspectorHeader, Row, State, View};
use crate::tui::widgets::Geometry;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, layout::Rect, style::Color};

const HEIGHT: u16 = 20;

fn row(id: &str, label: &str, detail: &str) -> Row {
    Row {
        id: id.into(),
        cells: vec![label.into()],
        detail: detail.into(),
    }
}

/// A Context tab with two sections of 30 and 90 estimated tokens.
fn context_view(sum_label: &str) -> View {
    View {
        inspector: Some(InspectorHeader {
            timeline: false,
            segments: vec![("System prompt".into(), 30), ("Tools".into(), 90)],
        }),
        title: "Context".into(),
        rows: vec![
            row("cost:0", sum_label, ""),
            row("item:a", "System prompt", "core instructions text"),
            row("item:b", "Tools", "tool schema text"),
        ],
        collection: true,
        ..View::default()
    }
}

fn render(width: u16, view: &View, selected: &str) -> (Buffer, Geometry) {
    let mut state = State::new(view);
    state.selected_row = Some(selected.into());
    let mut terminal = Terminal::new(TestBackend::new(width, HEIGHT)).unwrap();
    let mut geometry = Geometry::default();
    terminal
        .draw(|frame| geometry = draw(frame, frame.area(), view, &state))
        .unwrap();
    (terminal.backend().buffer().clone(), geometry)
}

/// The symbols of row `y` from column `from` up to, not including, `to`.
fn text(buffer: &Buffer, y: u16, from: u16, to: u16) -> String {
    (from..to).map(|x| buffer[(x, y)].symbol()).collect()
}

fn region(buffer: &Buffer, from: u16, to: u16) -> String {
    (0..buffer.area.height)
        .map(|y| text(buffer, y, from, to))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn bar_divides_the_full_width_by_cumulative_share_with_one_color_per_section() {
    let view = context_view("Section sum (not usage)  ~120 tokens");
    let (buffer, _) = render(120, &view, "cost:0");
    // Row 3 is the first row below the three-row tab header.
    for x in 0..120 {
        let cell = &buffer[(x, 3)];
        assert_eq!(cell.symbol(), "━", "column {x}");
        let color = if x < 30 { Color::Cyan } else { Color::Yellow };
        assert_eq!(cell.fg, color, "column {x}");
    }
    assert_eq!(
        text(&buffer, 4, 0, 120).trim_end(),
        " System prompt ~30  Tools ~90"
    );
    assert_eq!(buffer[(1, 4)].fg, Color::Cyan);
    assert_eq!(buffer[(20, 4)].fg, Color::Yellow);
    assert_eq!(
        text(&buffer, 5, 0, 120).trim_end(),
        "Section sum ~120 tokens · not provider usage"
    );
}

#[test]
fn total_line_is_partial_only_when_the_section_sum_row_says_so() {
    let partial = context_view("Section sum (partial; opaque prefix)  ~120 tokens");
    let (buffer, _) = render(120, &partial, "cost:0");
    assert_eq!(
        text(&buffer, 5, 0, 120).trim_end(),
        "Section sum (partial; opaque prefix) ~120 tokens · not provider usage"
    );

    // Another row's label that mentions "partial" does not mark the total.
    let mut complete = context_view("Section sum (not usage)  ~120 tokens");
    complete
        .rows
        .push(row("item:c", "partial tool output", "excerpt"));
    let (buffer, _) = render(120, &complete, "cost:0");
    assert_eq!(
        text(&buffer, 5, 0, 120).trim_end(),
        "Section sum ~120 tokens · not provider usage"
    );
}

#[test]
fn wide_body_previews_the_selected_row_right_of_a_border() {
    let view = context_view("Section sum (not usage)  ~120 tokens");
    let (buffer, geometry) = render(120, &view, "item:b");
    // 55 % of 120 columns list the rows; the preview starts after the border.
    for y in 6..HEIGHT {
        assert_eq!(buffer[(66, y)].symbol(), "│", "row {y}");
        assert_eq!(buffer[(66, y)].fg, Color::Cyan, "row {y}");
    }
    assert_eq!(text(&buffer, 6, 67, 99), "Detail preview · Enter to scroll");
    assert_eq!(geometry.document, Some(Rect::new(67, 6, 53, 14)));
    assert!(region(&buffer, 67, 120).contains("tool schema text"));
    assert!(!region(&buffer, 0, 66).contains("tool schema text"));

    let (buffer, _) = render(120, &view, "item:a");
    assert!(region(&buffer, 67, 120).contains("core instructions text"));

    // A row without detail shows the preview hint instead of an empty page.
    let (buffer, _) = render(120, &view, "cost:0");
    assert!(region(&buffer, 67, 120).contains("Select an item to preview."));
}

#[test]
fn preview_starts_at_exactly_100_columns() {
    let view = context_view("Section sum (not usage)  ~120 tokens");
    let (buffer, geometry) = render(100, &view, "item:b");
    assert_eq!(text(&buffer, 6, 56, 88), "Detail preview · Enter to scroll");
    assert_eq!(geometry.document, Some(Rect::new(56, 6, 44, 14)));
    assert!(region(&buffer, 56, 100).contains("tool schema text"));

    // Narrower views list rows only; Enter opens the full document.
    let (buffer, geometry) = render(99, &view, "item:b");
    let screen = region(&buffer, 0, 99);
    assert!(!screen.contains("Detail preview"));
    assert!(!screen.contains("tool schema text"));
    assert_eq!(geometry.document, None);
}
