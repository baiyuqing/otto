//! The selection against a transcript viewport that does not start at the
//! terminal origin: every screen cell maps to `(column - area.x, top + row -
//! area.y)` of the cached transcript rows.
use super::*;
use crate::tui::app::{Backend, Screen};
use crate::tui::entries::{Entry, EntryKind};
use ratatui::style::Modifier;
use std::collections::BTreeSet;
use unicode_width::UnicodeWidthStr;

const WIDTH: u16 = 20;

async fn app_with(entries: Vec<Entry>, test: impl AsyncFnOnce(&mut App)) {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut app = App::new(&Backend::Local(&controller));
    app.entries = entries;
    test(&mut app).await;
}

/// One prompt rendered as the six rows `❯ row 0 tail` and `  row N tail`.
fn prompt() -> Vec<Entry> {
    vec![Entry {
        kind: Some(EntryKind::User),
        raw: (0..6)
            .map(|n| format!("row {n} tail"))
            .collect::<Vec<_>>()
            .join("\n"),
        ..Default::default()
    }]
}

fn row_text(app: &App, row: usize) -> String {
    app.transcript_cache.rows(row..row + 1)[0]
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn sync_prompt(app: &mut App) {
    app.transcript_cache
        .sync(&app.entries, false, usize::from(WIDTH));
    assert_eq!(app.transcript_cache.row_count(), 6);
    assert_eq!(row_text(app, 0), "\u{276f} row 0 tail");
    assert_eq!(row_text(app, 2), "  row 2 tail");
}

fn reversed(buffer: &Buffer) -> BTreeSet<(u16, u16)> {
    let area = buffer.area;
    (area.top()..area.bottom())
        .flat_map(|y| (area.left()..area.right()).map(move |x| (x, y)))
        .filter(|&(x, y)| buffer[(x, y)].modifier.contains(Modifier::REVERSED))
        .collect()
}

#[tokio::test]
async fn an_offset_viewport_maps_screen_cells_to_cached_rows_for_copy_and_highlight() {
    app_with(prompt(), async |app| {
        sync_prompt(app);
        let mut selection = TranscriptSelection::default();
        // Rows 1..5 are visible at screen rows 2..6, starting at column 3.
        selection.viewport(Rect::new(3, 2, WIDTH, 4), 1, 6, false);
        assert!(selection.apply(DragPhase::Start, 3 + 2, 2));
        assert!(selection.apply(DragPhase::End, 3 + 6, 3));
        assert_eq!(selection.text(app).as_deref(), Some("row 1 tail\nrow 2"));

        let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 8));
        selection.highlight(&mut buffer);
        let first = (3 + 2..3 + WIDTH).map(|x| (x, 2));
        let second = (3..=3 + 6).map(|x| (x, 3));
        assert_eq!(reversed(&buffer), first.chain(second).collect());
    })
    .await;
}

#[tokio::test]
async fn a_drag_can_start_on_the_last_visible_row_of_an_offset_viewport() {
    app_with(prompt(), async |app| {
        sync_prompt(app);
        let mut selection = TranscriptSelection::default();
        selection.viewport(Rect::new(3, 2, WIDTH, 4), 1, 6, false);
        // Screen row 5 shows cached row 1 + 3 = 4.
        assert!(selection.apply(DragPhase::Start, 3 + 2, 5));
        assert!(selection.apply(DragPhase::End, 3 + 7, 5));
        assert_eq!(selection.text(app).as_deref(), Some("row 4"));
    })
    .await;
}

#[tokio::test]
async fn a_press_below_the_last_transcript_row_starts_no_selection() {
    app_with(prompt(), async |app| {
        sync_prompt(app);
        let mut selection = TranscriptSelection::default();
        // Eight screen rows for six transcript rows: rows 6 and 7 are blank.
        selection.viewport(Rect::new(3, 2, WIDTH, 8), 0, 6, false);
        assert!(!selection.apply(DragPhase::Start, 3 + 2, 2 + 7));
        assert!(!selection.active());
        assert!(!selection.apply(DragPhase::End, 3 + 6, 2 + 7));
        assert_eq!(selection.text(app), None);
    })
    .await;
}

#[tokio::test]
async fn returning_to_the_anchor_mid_drag_keeps_the_drag() {
    app_with(prompt(), async |app| {
        sync_prompt(app);
        let mut selection = TranscriptSelection::default();
        selection.viewport(Rect::new(3, 2, WIDTH, 6), 0, 6, false);
        assert!(selection.apply(DragPhase::Start, 3 + 2, 3));
        assert!(selection.apply(DragPhase::Extend, 3 + 2, 3));
        assert!(selection.active());
        assert!(selection.apply(DragPhase::Extend, 3 + 6, 3));
        assert!(selection.apply(DragPhase::End, 3 + 6, 3));
        assert_eq!(selection.text(app).as_deref(), Some("row 1"));
    })
    .await;
}

#[tokio::test]
async fn a_plain_click_leaves_no_highlight() {
    app_with(prompt(), async |app| {
        sync_prompt(app);
        let mut selection = TranscriptSelection::default();
        selection.viewport(Rect::new(3, 2, WIDTH, 6), 0, 6, false);
        assert!(selection.apply(DragPhase::Start, 3 + 4, 3));
        assert!(selection.apply(DragPhase::End, 3 + 4, 3));
        assert_eq!(selection.text(app), None);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 8));
        selection.highlight(&mut buffer);
        assert_eq!(reversed(&buffer), BTreeSet::new());
    })
    .await;
}

/// A new layout keeps the drag only while the rows under it are unchanged:
/// the same width and detail mode, and no fewer rows.
#[test]
fn a_new_viewport_keeps_the_drag_only_when_its_rows_still_exist() {
    let area = Rect::new(3, 2, WIDTH, 6);
    let dragging = || {
        let mut selection = TranscriptSelection::default();
        selection.viewport(area, 0, 6, false);
        assert!(selection.apply(DragPhase::Start, 3 + 2, 3));
        assert!(selection.apply(DragPhase::Extend, 3 + 6, 4));
        selection
    };
    let cases = [
        ("same layout", area, 6, false, true),
        ("streamed rows", area, 7, false, true),
        ("fewer rows", area, 5, false, false),
        ("wider", Rect::new(3, 2, WIDTH + 1, 6), 6, false, false),
        ("details", area, 6, true, false),
    ];
    for (name, area, rows, details, kept) in cases {
        let mut selection = dragging();
        selection.viewport(area, 0, rows, details);
        assert_eq!(selection.active(), kept, "{name}");
    }
}

fn tool_with_hint() -> Vec<Entry> {
    vec![Entry {
        kind: Some(EntryKind::Tool),
        tool_name: "bash".into(),
        tool_done: true,
        tool_output: "one\ntwo\nthree\nfour\nfive\nsix".into(),
        ..Default::default()
    }]
}

/// The cached row holding `(Ctrl+O)` and the display columns it covers.
fn hint_cells(app: &App) -> (usize, std::ops::Range<usize>) {
    let rows = app.transcript_cache.row_count();
    (0..rows)
        .find_map(|row| {
            let text = row_text(app, row);
            text.find("(Ctrl+O)").map(|byte| {
                let start = text[..byte].width();
                (row, start..start + "(Ctrl+O)".width())
            })
        })
        .expect("hint row")
}

#[tokio::test]
async fn the_tool_hint_is_hit_tested_at_its_cells_in_an_offset_viewport() {
    app_with(tool_with_hint(), async |app| {
        let width = 40_u16;
        app.transcript_cache
            .sync(&app.entries, false, usize::from(width));
        let rows = app.transcript_cache.row_count();
        let (row, columns) = hint_cells(app);
        let screen_row = 2 + row as u16;
        let screen = |col: usize| 3 + col as u16;
        let mut selection = TranscriptSelection::default();
        // The hint row is the last visible row.
        selection.viewport(Rect::new(3, 2, width, row as u16 + 1), 0, rows, false);
        for col in columns.clone() {
            assert!(
                selection.tool_hint_at(app, screen(col), screen_row),
                "column {col}"
            );
        }
        assert!(!selection.tool_hint_at(app, screen(columns.start - 1), screen_row));
        assert!(!selection.tool_hint_at(app, screen(columns.end), screen_row));
        // The hint row is just below a viewport that ends one row earlier.
        selection.viewport(Rect::new(3, 2, width, row as u16), 0, rows, false);
        assert!(!selection.tool_hint_at(app, screen(columns.start), screen_row));
    })
    .await;
}

#[tokio::test]
async fn a_held_edge_drag_stops_when_the_observer_screen_opens() {
    // Autoscroll reads only the viewport and the scroll offsets.
    app_with(Vec::new(), async |app| {
        let area = Rect::new(1, 0, 78, 20);
        app.transcript_selection.viewport(area, 20, 80, false);
        app.max_scroll = 61;
        app.scroll = Some(20);
        assert!(app.transcript_selection.apply(DragPhase::Start, 4, 5));
        assert!(app.transcript_selection.apply(DragPhase::Extend, 4, 19));
        tick(app);
        assert_eq!(app.scroll, Some(21), "a held bottom-edge drag scrolls");

        app.screen = Screen::Observer;
        tick(app);
        assert_eq!(app.scroll, Some(21), "no scroll behind the observer");
        assert!(!app.transcript_selection.active());
    })
    .await;
}
