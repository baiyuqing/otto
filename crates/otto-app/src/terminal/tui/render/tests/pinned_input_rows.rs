//! Rows above the composer for inputs waiting for, or sent to, the next turn.

use super::*;

fn queue_local(app: &mut App, id: &str, text: &str) {
    app.queued_input.queue(text.into(), Some(id.into()));
}

fn assistant_entries(count: usize) -> Vec<Entry> {
    (0..count)
        .map(|index| Entry {
            kind: Some(EntryKind::Assistant),
            raw: format!("assistant output {index}"),
            ..Default::default()
        })
        .collect()
}

fn title_row(rows: &[String]) -> usize {
    rows.iter()
        .position(|row| row.contains("Enter no action · Esc cancels turn"))
        .unwrap_or_else(|| panic!("composer title missing: {rows:?}"))
}

#[tokio::test]
async fn a_queued_input_stays_above_the_composer_while_the_transcript_scrolls() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.start_turn();
    queue_local(&mut app, "in-1", "ask about the release");
    for count in [3, 40] {
        app.entries = assistant_entries(count);
        app.scroll = None;
        let rows = screen_rows(&mut app, 80, 14);
        let queued = rows
            .iter()
            .position(|row| row.contains("[in-1] ask about the release"))
            .unwrap_or_else(|| panic!("queued row missing with {count} entries: {rows:?}"));
        assert!(queued < title_row(&rows), "{rows:?}");
        assert!(
            rows.iter()
                .any(|row| row.contains(&format!("assistant output {}", count - 1))),
            "the newest output is shown with the queued row: {rows:?}"
        );
        let banner = drawn(&mut app, 80, 14);
        assert_eq!(
            banner
                .cell((SIDE_MARGIN, queued as u16))
                .map(|cell| cell.bg),
            Some(QUEUED_BACKGROUND),
            "the row is banded"
        );
    }
    // Scrolled to the top, the row still does not leave the screen.
    app.scroll = Some(0);
    let rows = screen_rows(&mut app, 80, 14);
    assert!(rows.iter().any(|row| row.contains("[in-1] ask about")));
}

#[tokio::test]
async fn rows_show_ids_phases_and_the_first_line_of_each_text() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.start_turn();
    app.pinned_inputs
        .start_sending("in-1".into(), "unconfirmed".into());
    app.pinned_inputs.settle(
        "in-1",
        "unconfirmed",
        crate::terminal::tui::app::SendOutcome::Uncertain,
    );
    app.pinned_inputs
        .start_sending("in-2".into(), "on its way".into());
    queue_local(&mut app, "in-3", "first line\nsecond line");
    app.queued_input.queue("/memory search vim".into(), None);

    let rows = screen_rows(&mut app, 100, 20);
    let at = |needle: &str| {
        rows.iter()
            .position(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("{needle} missing: {rows:?}"))
    };
    let uncertain = at("[in-1] uncertain · /inputs · unconfirmed");
    let sending = at("[in-2] sending · on its way");
    let header = at("Queued 2 · Ctrl+U withdraw next");
    assert_eq!(
        (header, uncertain, sending),
        (header, header + 1, header + 2)
    );
    assert_eq!(at("[in-3] first line…"), header + 3);
    assert_eq!(at("/memory search vim"), header + 4);
    assert!(!rows[header + 4].contains('['), "commands have no id");
    assert!(rows.iter().all(|row| !row.contains("second line")));
}

#[tokio::test]
async fn control_characters_in_a_row_are_escaped() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.start_turn();
    queue_local(&mut app, "in-1", "tab\there \u{1b}[31m");
    let rows = screen_rows(&mut app, 100, 20);
    assert!(
        rows.iter()
            .any(|row| row.contains(r"[in-1] tab\x09here \x1b[31m")),
        "{rows:?}"
    );
}

#[tokio::test]
async fn sending_and_uncertain_rows_alone_have_no_queue_header() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.pinned_inputs
        .start_sending("in-1".into(), "only sending".into());
    let rows = screen_rows(&mut app, 80, 14);
    assert!(
        rows.iter()
            .any(|row| row.contains("[in-1] sending · only sending"))
    );
    assert!(rows.iter().all(|row| !row.contains("Ctrl+U withdraw")));
}

#[tokio::test]
async fn long_rows_are_cut_by_display_width_and_end_with_an_ellipsis() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.start_turn();
    queue_local(&mut app, "in-1", &"界".repeat(60));
    let (width, height) = (40u16, 12u16);
    let rows = screen_rows(&mut app, width, height);
    let row = rows
        .iter()
        .find(|row| row.contains("[in-1] 界"))
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert!(row.ends_with('…'), "{row}");
    // `screen_rows` joins cell symbols; the cell after a wide character is a space.
    let wide = row.matches('界').count();
    let columns = "[in-1] ".len() + wide * 2 + 1;
    assert!(
        columns <= usize::from(width - 2 * SIDE_MARGIN),
        "{columns}: {row}"
    );
    assert!(wide >= 10, "the row keeps as much text as fits: {row}");
}

#[tokio::test]
async fn more_than_four_rows_end_with_a_count_of_the_hidden_ones() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.start_turn();
    for index in 1..=6 {
        queue_local(&mut app, &format!("in-{index}"), &format!("text {index}"));
    }
    let rows = screen_rows(&mut app, 80, 20);
    let header = rows
        .iter()
        .position(|row| row.contains("Queued 6 · Ctrl+U withdraw next"))
        .unwrap_or_else(|| panic!("{rows:?}"));
    for index in 1..=3 {
        assert!(rows[header + index].contains(&format!("[in-{index}] text {index}")));
    }
    assert!(rows[header + 4].contains("+3 more"), "{rows:?}");
    assert!(rows.iter().all(|row| !row.contains("text 4")));
    assert_eq!(header + 5, title_row(&rows));
}

#[tokio::test]
async fn at_the_minimum_height_the_banner_leaves_the_transcript_and_composer_rows() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries = assistant_entries(10);
    app.start_turn();
    for index in 1..=6 {
        queue_local(&mut app, &format!("in-{index}"), &format!("text {index}"));
    }
    let rows = screen_rows(&mut app, 80, MIN_TERMINAL_HEIGHT);
    assert_eq!(rows.len(), usize::from(MIN_TERMINAL_HEIGHT));
    // transcript row, two banner rows, three composer rows, gap, status.
    assert!(rows[0].contains("waiting for model"), "{rows:?}");
    assert_eq!(title_row(&rows), 3, "{rows:?}");
    assert!(rows[4].contains('❯'), "{rows:?}");
    assert!(rows[5].contains('─'), "{rows:?}");
    assert!(rows[1].contains("[in-1] text 1"), "{rows:?}");
    assert!(rows[2].contains("+5 more"), "{rows:?}");
}
