//! Exact-screen tests for `draw_surface`: header and footer heights, the
//! action row, list rows and their detail preview, table highlight, and field
//! targets with the caret position.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use super::*;
use crate::tui::interaction::{Action, Field, Intent, Row};

const WIDTH: u16 = 60;
const HINT: &str = "Tab focus · ↑/↓ navigate · Enter select · Esc back";

struct Drawn {
    lines: Vec<String>,
    geometry: Geometry,
    buffer: Buffer,
}

fn draw(view: &View, state: &State, height: u16) -> Drawn {
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, height)).expect("terminal");
    let mut geometry = Geometry::default();
    terminal
        .draw(|frame| geometry = draw_surface(frame, frame.area(), view, state))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let lines = (0..height)
        .map(|y| {
            (0..WIDTH)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    Drawn {
        lines,
        geometry,
        buffer,
    }
}

fn rule() -> String {
    "─".repeat(usize::from(WIDTH))
}

/// The expected screen rows; `"RULE"` stands for a full-width border row.
fn screen(rows: &[&str]) -> Vec<String> {
    rows.iter()
        .map(|row| {
            if *row == "RULE" {
                rule()
            } else {
                (*row).to_owned()
            }
        })
        .collect()
}

fn action(id: &str, label: &str, enabled: bool, reason: Option<&str>) -> Action {
    Action {
        id: id.into(),
        label: label.into(),
        enabled,
        reason: reason.map(str::to_owned),
        ..Action::default()
    }
}

fn row(id: &str, cells: &[&str], detail: &str) -> Row {
    Row {
        id: id.into(),
        cells: cells.iter().map(|cell| (*cell).to_owned()).collect(),
        detail: detail.into(),
    }
}

#[test]
fn below_twelve_rows_without_a_notice_the_header_is_the_title_and_its_border() {
    let view = View {
        title: "Items".into(),
        ..View::default()
    };
    let drawn = draw(&view, &State::new(&view), 11);
    assert_eq!(
        drawn.lines,
        screen(&[
            "Items", "RULE", "No items", "", "", "", "", "", "RULE", HINT, ""
        ])
    );
}

#[test]
fn from_twelve_rows_the_header_keeps_a_blank_row_under_the_title() {
    let view = View {
        title: "Items".into(),
        ..View::default()
    };
    let drawn = draw(&view, &State::new(&view), 12);
    assert_eq!(
        drawn.lines,
        screen(&[
            "Items", "", "RULE", "No items", "", "", "", "", "", "RULE", HINT, ""
        ])
    );
}

#[test]
fn a_notice_keeps_the_three_row_header_below_twelve_rows() {
    let view = View {
        title: "Items".into(),
        notice: Some("Queued for review".into()),
        ..View::default()
    };
    let drawn = draw(&view, &State::new(&view), 11);
    assert_eq!(
        drawn.lines,
        screen(&[
            "Items",
            "Queued for review",
            "RULE",
            "No items",
            "",
            "",
            "",
            "",
            "RULE",
            HINT,
            ""
        ])
    );
}

#[test]
fn a_disabled_action_reason_gets_its_own_footer_row() {
    let view = View {
        title: "Actions".into(),
        actions: vec![
            action("save", "Save", true, None),
            action("delete", "Delete", false, Some("Read-only session")),
        ],
        ..View::default()
    };
    let state = State::new(&view);
    assert_eq!(state.focus, Focus::Actions);
    let drawn = draw(&view, &state, 10);
    let actions = format!("› Save{}Delete", " ".repeat(26));
    assert_eq!(
        drawn.lines,
        screen(&[
            "Actions",
            "RULE",
            "No items",
            "",
            "",
            "",
            "RULE",
            &actions,
            "Read-only session",
            HINT
        ])
    );
    assert_eq!(
        drawn.geometry.actions,
        [
            ("save".to_owned(), Rect::new(0, 7, 30, 1)),
            ("delete".to_owned(), Rect::new(30, 7, 30, 1)),
        ]
    );
    // The focused, selected and enabled action is black on cyan; a disabled
    // action is dark gray.
    let save = &drawn.buffer[(0, 7)];
    assert_eq!((save.fg, save.bg), (Color::Black, Color::Cyan));
    assert!(save.modifier.contains(Modifier::BOLD));
    let delete = &drawn.buffer[(32, 7)];
    assert_eq!(delete.symbol(), "D");
    assert_eq!((delete.fg, delete.bg), (Color::DarkGray, Color::Reset));
}

#[test]
fn the_reason_shown_is_the_first_disabled_action_that_has_one() {
    let view = View {
        title: "Actions".into(),
        actions: vec![
            action("archive", "Archive", false, None),
            action("delete", "Delete", false, Some("Read-only session")),
        ],
        ..View::default()
    };
    let drawn = draw(&view, &State::new(&view), 10);
    let actions = format!("  Archive{}  Delete", " ".repeat(21));
    assert_eq!(
        drawn.lines,
        screen(&[
            "Actions",
            "RULE",
            "No items",
            "",
            "",
            "",
            "RULE",
            &actions,
            "Read-only session",
            HINT
        ])
    );
}

#[test]
fn a_disabled_action_without_a_reason_adds_no_footer_row() {
    let view = View {
        title: "Actions".into(),
        actions: vec![
            action("save", "Save", true, None),
            action("archive", "Archive", false, None),
        ],
        ..View::default()
    };
    let drawn = draw(&view, &State::new(&view), 10);
    let actions = format!("› Save{}  Archive", " ".repeat(24));
    assert_eq!(
        drawn.lines,
        screen(&[
            "Actions", "RULE", "No items", "", "", "", "", "RULE", &actions, HINT
        ])
    );
    // The enabled action that is not selected is cyan on the default background.
    let mut state = State::new(&view);
    state.selected_action = Some("archive".into());
    let drawn = draw(&view, &state, 10);
    let save = &drawn.buffer[(2, 8)];
    assert_eq!(save.symbol(), "S");
    assert_eq!((save.fg, save.bg), (Color::Cyan, Color::Reset));
}

#[test]
fn a_pending_operation_adds_a_working_row_to_the_footer() {
    let view = View {
        title: "Actions".into(),
        actions: vec![action("save", "Save", true, None)],
        ..View::default()
    };
    let mut state = State::new(&view);
    state.pending = true;
    let drawn = draw(&view, &state, 10);
    assert_eq!(
        drawn.lines,
        screen(&[
            "Actions",
            "RULE",
            "No items",
            "",
            "",
            "",
            "RULE",
            "› Save",
            "Working…",
            HINT
        ])
    );
}

#[test]
fn list_rows_without_detail_fill_the_body_and_mark_only_the_focused_selection() {
    let view = View {
        title: "Agents".into(),
        rows: vec![
            row("one", &["Alpha", "ready"], ""),
            row("two", &["Beta", "idle"], ""),
        ],
        ..View::default()
    };
    let state = State::new(&view);
    assert_eq!(state.focus, Focus::Rows);
    let drawn = draw(&view, &state, 10);
    assert_eq!(
        drawn.lines,
        screen(&[
            "Agents",
            "RULE",
            "› Alpha  ready",
            "  Beta  idle",
            "",
            "",
            "",
            "RULE",
            HINT,
            ""
        ])
    );
    assert_eq!(drawn.geometry.rows, Some(Rect::new(0, 2, WIDTH, 5)));
    assert_eq!(drawn.geometry.page_rows, 5);
    // The selected row has the selection background across the row; the
    // separator between cells is dark gray.
    assert_eq!(drawn.buffer[(40, 2)].bg, Color::DarkGray);
    assert_eq!(drawn.buffer[(40, 3)].bg, Color::Reset);
    assert_eq!(drawn.buffer[(0, 2)].fg, Color::Cyan);
    assert_eq!(drawn.buffer[(6, 3)].fg, Color::DarkGray);
}

#[test]
fn a_selected_row_is_not_marked_while_focus_is_elsewhere() {
    let view = View {
        title: "Agents".into(),
        rows: vec![row("one", &["Alpha"], ""), row("two", &["Beta"], "")],
        actions: vec![action("open", "Open", true, None)],
        ..View::default()
    };
    let mut state = State::new(&view);
    state.handle(&view, Intent::NextFocus);
    assert_eq!(state.focus, Focus::Actions);
    let drawn = draw(&view, &state, 10);
    assert_eq!(drawn.lines[2], "  Alpha");
    assert_eq!(drawn.lines[3], "  Beta");
    assert_eq!(drawn.buffer[(40, 2)].bg, Color::DarkGray);
}

#[test]
fn only_the_selected_row_shows_the_first_line_of_its_detail() {
    let view = View {
        title: "Agents".into(),
        rows: vec![
            row("one", &["Alpha"], "First line\nSecond line"),
            row("two", &["Beta"], "Beta detail"),
        ],
        ..View::default()
    };
    let state = State::new(&view);
    let drawn = draw(&view, &state, 20);
    let rows = drawn.geometry.rows.expect("rows area");
    let document = drawn.geometry.document.expect("document area");
    assert_eq!(rows.y, 3);
    assert_eq!(document.y, rows.bottom());
    let listed: Vec<_> = (rows.top()..rows.bottom())
        .map(|y| drawn.lines[usize::from(y)].as_str())
        .collect();
    let mut expected = vec!["› Alpha", "   First line", "  Beta"];
    expected.resize(usize::from(rows.height), "");
    assert_eq!(listed, expected);
    assert_eq!(drawn.buffer[(3, 4)].fg, Color::DarkGray);
    // While the rows have focus a page moves by the rows area, not the document.
    assert_eq!(drawn.geometry.page_rows, rows.height);
    assert_ne!(rows.height, document.height - 2);
    let inner = usize::from(WIDTH) - 2;
    assert_eq!(
        &drawn.lines[usize::from(document.y) + 1..usize::from(document.y) + 3],
        [
            format!("│{:<inner$}│", "First line"),
            format!("│{:<inner$}│", "Second line")
        ]
    );
}

#[test]
fn a_detail_equal_to_the_view_document_is_not_repeated_under_the_row() {
    let view = View {
        title: "Agents".into(),
        rows: vec![
            row("one", &["Alpha"], "Shared text"),
            row("two", &["Beta"], ""),
        ],
        document: "Shared text".into(),
        ..View::default()
    };
    let state = State::new(&view);
    let drawn = draw(&view, &state, 20);
    let rows = drawn.geometry.rows.expect("rows area");
    assert_eq!(drawn.lines[usize::from(rows.y)], "› Alpha");
    assert_eq!(drawn.lines[usize::from(rows.y) + 1], "  Beta");
}

#[test]
fn a_table_marks_the_focused_selected_row_with_the_highlight_symbol() {
    let view = View {
        title: "Agents".into(),
        columns: vec!["Name".into(), "State".into()],
        rows: vec![
            row("one", &["Alpha", "ready"], ""),
            row("two", &["Beta", "idle"], ""),
        ],
        ..View::default()
    };
    let state = State::new(&view);
    let drawn = draw(&view, &state, 10);
    let symbol = |y: usize| drawn.lines[y].chars().take(2).collect::<String>();
    assert!(
        drawn.lines[2].trim_start().starts_with("Name"),
        "{:?}",
        drawn.lines
    );
    assert_eq!(symbol(3), "› ");
    assert!(
        drawn.lines[3][4..].starts_with("Alpha"),
        "{:?}",
        drawn.lines
    );
    assert_eq!(symbol(4), "  ");
    assert!(drawn.lines[4][2..].starts_with("Beta"), "{:?}", drawn.lines);
}

fn profile() -> View {
    View {
        title: "Profile".into(),
        fields: vec![
            Field {
                id: "name".into(),
                label: "Name".into(),
                value: "Draft".into(),
                max_bytes: 64,
                ..Field::default()
            },
            Field {
                id: "notes".into(),
                label: "Notes".into(),
                value: "one\ntwo".into(),
                multiline: true,
                max_bytes: 64,
                ..Field::default()
            },
        ],
        ..View::default()
    }
}

#[test]
fn field_targets_divide_the_body_and_the_caret_follows_the_focused_draft() {
    // The body has five rows: "Name" takes two (label and value) and "Notes"
    // the remaining three (label and two value lines).
    let view = profile();
    let state = State::new(&view);
    assert_eq!(state.focus, Focus::Field("name".into()));
    let drawn = draw(&view, &state, 10);
    assert_eq!(
        drawn.lines,
        screen(&[
            "Profile", "RULE", "› Name", "  Draft", "  Notes", "  one", "  two", "RULE", HINT, ""
        ])
    );
    assert_eq!(
        drawn.geometry.fields,
        [
            ("name".to_owned(), Rect::new(0, 2, WIDTH, 2)),
            ("notes".to_owned(), Rect::new(0, 4, WIDTH, 3)),
        ]
    );
    // After "  Draft" on the value row of "Name".
    assert_eq!(drawn.geometry.cursor, Some((7, 3)));
    assert_eq!(drawn.geometry.page_rows, 2);
    assert_eq!(drawn.buffer[(2, 2)].fg, Color::Cyan);
    assert_eq!(drawn.buffer[(2, 4)].fg, Color::DarkGray);
    assert!(drawn.buffer[(2, 4)].modifier.contains(Modifier::BOLD));
}

#[test]
fn the_caret_of_a_multiline_draft_is_on_its_last_line() {
    let view = profile();
    let mut state = State::new(&view);
    state.focus = Focus::Field("notes".into());
    let drawn = draw(&view, &state, 10);
    assert_eq!(
        drawn.lines,
        screen(&[
            "Profile",
            "RULE",
            "  Name",
            "  Draft",
            "› Notes",
            "  one",
            "  two",
            "RULE",
            HINT,
            ""
        ])
    );
    // After "  two", the second value line of "Notes".
    assert_eq!(drawn.geometry.cursor, Some((5, 6)));
    assert_eq!(drawn.geometry.page_rows, 3);
}
