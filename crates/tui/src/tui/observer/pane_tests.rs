//! Exact observer frames (pane heights, pages, notices, focus colors), title
//! clicks, scroll keys, snapshot conversion and binding retention on a scope reset.
use super::*;
use crossterm::event::KeyModifiers;
use otto_config::ui::ObserverBindings;
use otto_subagent::tasks::observed::{ObserverEntry, ObserverTask};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

const WIDTH: usize = 80;
const HEADER: &str = "Sub-agents · read-only · F6: toggle · Esc: main";
const LOADING: &str = "Loading child history…";

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn row(id: &str, status: &str) -> TaskRow {
    TaskRow {
        task_id: id.into(),
        parent_session: "parent".into(),
        description: format!("description {id}"),
        status: status.into(),
        ..TaskRow::default()
    }
}

fn observer(rows: &[(&str, &str)]) -> Observer {
    let mut observer = Observer::default();
    observer.reset_scope("/work", "parent");
    observer.rows(rows.iter().map(|(id, status)| row(id, status)).collect());
    observer
}

fn draw(observer: &mut Observer, area: Rect, terminal: (u16, u16)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(terminal.0, terminal.1)).unwrap();
    terminal
        .draw(|frame| observer.draw(frame, area, true))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn screen(observer: &mut Observer, height: u16) -> Vec<String> {
    let buffer = draw(
        observer,
        Rect::new(0, 0, WIDTH as u16, height),
        (WIDTH as u16, height),
    );
    (0..height)
        .map(|y| {
            (0..WIDTH as u16)
                .map(|x| buffer.cell((x, y)).unwrap().symbol())
                .collect()
        })
        .collect()
}

fn pad(text: &str) -> String {
    format!("{text}{}", " ".repeat(WIDTH - text.chars().count()))
}

fn footer(page: &str) -> String {
    pad(&format!(
        "Tab/Shift+Tab: panes · Enter: toggle · PgUp/PgDn: scroll · Home/End · {page}"
    ))
}

/// The rows of an expanded pane: a titled top border, `first` on the first
/// inner row, empty inner rows and a bottom border, `height` rows in all.
fn pane(title: &str, first: &str, height: usize) -> Vec<String> {
    let body = |text: &str| format!("│{text}{}│", " ".repeat(WIDTH - 2 - text.chars().count()));
    let mut rows = vec![format!(
        "┌{title}{}┐",
        "─".repeat(WIDTH - 2 - title.chars().count())
    )];
    rows.push(body(first));
    rows.extend((3..height).map(|_| body("")));
    rows.push(format!("└{}┘", "─".repeat(WIDTH - 2)));
    rows
}

fn running(id: &str) -> String {
    format!("▾ {id} · running · description {id}")
}

fn expected(parts: Vec<Vec<String>>) -> Vec<String> {
    parts.into_iter().flatten().collect()
}

/// Expanded panes split the content rows; integer division gives the last pane
/// the remainder (11 content rows: 5 and 6).
#[test]
fn two_expanded_panes_split_an_odd_content_height_with_the_remainder_last() {
    let mut observer = observer(&[("a", "running"), ("b", "running")]);
    assert_eq!(
        screen(&mut observer, 13),
        expected(vec![
            vec![pad(HEADER)],
            pane(&running("a"), LOADING, 5),
            pane(&running("b"), LOADING, 6),
            vec![footer("1/1")],
        ])
    );
}

#[test]
fn three_expanded_panes_on_one_page_each_get_a_third_of_the_content() {
    let mut observer = observer(&[("a", "running"), ("b", "running"), ("c", "running")]);
    assert_eq!(
        screen(&mut observer, 17),
        expected(vec![
            vec![pad(HEADER)],
            pane(&running("a"), LOADING, 5),
            pane(&running("b"), LOADING, 5),
            pane(&running("c"), LOADING, 5),
            vec![footer("1/1")],
        ])
    );
}

/// A compact (terminal-status) pane takes one row; the expanded pane takes the
/// rest. The focused pane is cyan and the others dark gray.
#[test]
fn a_compact_pane_takes_one_row_and_focus_colors_the_focused_pane() {
    let mut observer = observer(&[("a", "running"), ("d", "succeeded")]);
    assert_eq!(
        screen(&mut observer, 12),
        expected(vec![
            vec![pad(HEADER)],
            pane(&running("a"), LOADING, 9),
            vec![pad("▸ d · succeeded · description d")],
            vec![footer("1/1")],
        ])
    );
    let area = Rect::new(0, 0, WIDTH as u16, 12);
    let colors = |buffer: &Buffer| {
        (
            buffer.cell((0, 1)).unwrap().fg,
            buffer.cell((0, 10)).unwrap().fg,
        )
    };
    let focused_expanded = draw(&mut observer, area, (WIDTH as u16, 12));
    assert_eq!(colors(&focused_expanded), (Color::Cyan, Color::DarkGray));
    observer.focused = 1;
    let focused_compact = draw(&mut observer, area, (WIDTH as u16, 12));
    assert_eq!(colors(&focused_compact), (Color::DarkGray, Color::Cyan));
}

/// The truncation notice takes the row below the header and the panes start
/// below it; an empty loaded pane says it waits for visible output.
#[test]
fn the_truncation_notice_sits_below_the_header_and_shifts_the_panes() {
    let mut observer = observer(&[]);
    observer.snapshot(ObserverSnapshot {
        tasks: vec![ObserverTask {
            row: row("a", "running"),
            entries: Vec::new(),
            missing: false,
        }],
        truncated: true,
    });
    assert_eq!(
        screen(&mut observer, 12),
        expected(vec![
            vec![pad(HEADER)],
            vec![pad(
                "Only recent sub-agents shown; use /agents for older tasks"
            )],
            pane(&running("a"), "Waiting for visible child output…", 9),
            vec![footer("1/1")],
        ])
    );
}

#[test]
fn with_no_content_rows_one_pane_is_still_page_one_of_one() {
    let mut observer = observer(&[("a", "running")]);
    assert_eq!(screen(&mut observer, 2), [pad(HEADER), footer("1/1")]);
}

/// A pane three rows tall has one inner row, which shows the newest line.
#[test]
fn a_three_row_pane_renders_its_single_inner_row() {
    let mut observer = observer(&[("a", "running")]);
    assert_eq!(
        screen(&mut observer, 5),
        expected(vec![
            vec![pad(HEADER)],
            pane(&running("a"), LOADING, 3),
            vec![footer("1/1")],
        ])
    );
}

/// Only a click on a pane's title row, within its columns, toggles it and
/// focuses it.
#[test]
fn a_title_click_inside_the_pane_columns_toggles_and_focuses_that_pane() {
    let mut observer = observer(&[("a", "running"), ("b", "running")]);
    let area = Rect::new(0, 0, 60, 12);
    draw(&mut observer, area, (80, 12));
    assert!(!observer.toggle_at(5, 7), "a body row is not a title");
    assert!(!observer.toggle_at(60, 6), "the column after the pane");
    assert!(!observer.is_collapsed(1));
    assert_eq!(observer.focused, 0);
    assert!(observer.toggle_at(59, 6), "the last column of b's title");
    assert_eq!(observer.focused, 1);
    assert!(observer.is_collapsed(1));
    assert!(!observer.is_collapsed(0));
    let buffer = draw(&mut observer, area, (80, 12));
    let title: String = (0..5)
        .map(|x| buffer.cell((x, 10)).unwrap().symbol())
        .collect();
    assert_eq!(title, "▸ b ·");
    assert!(observer.toggle_at(0, 10));
    assert!(!observer.is_collapsed(1));
    assert!(observer.toggle_at(0, 1));
    assert_eq!(observer.focused, 0);
    assert!(observer.is_collapsed(0));
}

/// Up/Down move one row, PgUp/PgDn one page, Home pins the oldest row, and
/// reaching the last row going down follows new output again (None).
#[test]
fn scroll_keys_move_by_row_and_page_and_resume_following_at_the_bottom() {
    let mut observer = observer(&[("a", "running"), ("b", "running")]);
    observer.panes[0].max_scroll = 20;
    observer.panes[0].page_rows = 6;
    let mut press = |code: KeyCode| {
        observer.key(key(code));
        observer.panes[0].scroll
    };
    assert_eq!(press(KeyCode::Up), Some(19));
    assert_eq!(press(KeyCode::Up), Some(18));
    assert_eq!(press(KeyCode::Down), Some(19));
    assert_eq!(press(KeyCode::Down), None);
    assert_eq!(press(KeyCode::Home), Some(0));
    assert_eq!(press(KeyCode::Up), Some(0));
    assert_eq!(press(KeyCode::Down), Some(1));
    assert_eq!(press(KeyCode::PageDown), Some(7));
    assert_eq!(press(KeyCode::PageUp), Some(1));
    assert_eq!(press(KeyCode::PageUp), Some(0));
    assert_eq!(press(KeyCode::PageDown), Some(6));
    assert_eq!(press(KeyCode::PageDown), Some(12));
    assert_eq!(press(KeyCode::PageDown), Some(18));
    assert_eq!(press(KeyCode::PageDown), None);
    assert_eq!(press(KeyCode::PageUp), Some(14));
    assert_eq!(press(KeyCode::End), None);
    assert_eq!(
        observer.panes[1].scroll, None,
        "only the focused pane scrolls"
    );
}

#[test]
fn shift_tab_from_the_first_pane_wraps_to_the_last() {
    let mut observer = observer(&[("a", "running"), ("b", "running"), ("c", "running")]);
    observer.key(key(KeyCode::BackTab));
    assert_eq!(observer.focused, 2);
    observer.key(key(KeyCode::BackTab));
    assert_eq!(observer.focused, 1);
    observer.key(key(KeyCode::Tab));
    observer.key(key(KeyCode::Tab));
    assert_eq!(observer.focused, 0);
}

/// Snapshot entries keep the tool call fields; system entries are dropped.
#[test]
fn snapshot_entries_keep_tool_arguments_output_and_error() {
    let mut observer = observer(&[]);
    let entry = |kind: ObserverEntryKind, text: &str| ObserverEntry {
        kind,
        text: text.into(),
        ..ObserverEntry::default()
    };
    observer.snapshot(ObserverSnapshot {
        tasks: vec![ObserverTask {
            row: row("a", "running"),
            entries: vec![
                entry(ObserverEntryKind::Assistant, "partial"),
                ObserverEntry {
                    kind: ObserverEntryKind::Tool,
                    tool_name: "bash".into(),
                    tool_args: r#"{"command":"ls"}"#.into(),
                    tool_output: "a.txt".into(),
                    tool_done: true,
                    tool_error: true,
                    ..ObserverEntry::default()
                },
                entry(ObserverEntryKind::System, "internal"),
                entry(ObserverEntryKind::Error, "failed"),
            ],
            missing: false,
        }],
        truncated: false,
    });
    assert_eq!(
        observer.panes[0].entries,
        [
            Entry {
                kind: Some(EntryKind::Assistant),
                raw: "partial".into(),
                ..Entry::default()
            },
            Entry {
                kind: Some(EntryKind::Tool),
                tool_name: "bash".into(),
                tool_args: r#"{"command":"ls"}"#.into(),
                tool_output: "a.txt".into(),
                tool_done: true,
                tool_error: true,
                ..Entry::default()
            },
            Entry {
                kind: Some(EntryKind::Error),
                raw: "failed".into(),
                ..Entry::default()
            },
        ]
    );
}

/// Bindings come from configuration, not from the session: a scope change
/// discards panes but keeps the configured keys and their labels.
#[test]
fn a_scope_change_keeps_the_configured_bindings() {
    let mut observer = observer(&[("a", "running")]);
    observer.bindings = bindings::Bindings::parse(&ObserverBindings {
        toggle: "F8".into(),
        ..ObserverBindings::default()
    })
    .unwrap();
    observer.reset_scope("/work", "other-parent");
    assert!(observer.panes.is_empty());
    assert_eq!(observer.bindings.label, "F8: toggle · Esc: main");
    let rows = screen(&mut observer, 4);
    assert_eq!(
        rows[0],
        pad("Sub-agents · read-only · F8: toggle · Esc: main")
    );
    // The 84-character notice is cut at the 80-column width.
    assert_eq!(
        rows[1],
        "No sub-agents. Delegate a task from the main conversation; F8 returns to your dr"
    );
}
