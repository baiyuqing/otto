//! The transcript is drawn from a window of cached rows; the frame must equal
//! drawing the full row list with a scroll offset.

use super::*;

/// Reference: the rows `draw_transcript` showed before the cache, a slice of
/// the pure transcript function at the clamped scroll offset.
fn expected_transcript_rows(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let full = transcript::lines(&app.entries, app.show_details, width as usize);
    let bottom = full.len().saturating_sub(height as usize);
    let top = app.scroll.map_or(bottom, |top| (top as usize).min(bottom));
    full.iter()
        .skip(top)
        .take(height as usize)
        .map(line_text)
        .collect()
}

fn transcript_rows_on_screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| draw_transcript(frame, app, Rect::new(0, 0, width, height)))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    (0..height)
        .map(|y| {
            (0..width)
                .filter_map(|x| buffer.cell((x, y)))
                .map(|cell| cell.symbol())
                .collect::<String>()
        })
        .collect()
}

fn padded(rows: Vec<String>, width: u16, height: u16) -> Vec<String> {
    (0..height as usize)
        .map(|index| {
            let mut row = rows.get(index).cloned().unwrap_or_default();
            let used = unicode_width::UnicodeWidthStr::width(row.as_str());
            row.push_str(&" ".repeat((width as usize).saturating_sub(used)));
            row
        })
        .collect()
}

#[tokio::test]
async fn windowed_transcript_matches_the_full_list_at_every_scroll() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    for index in 0..8 {
        app.entries.push(Entry {
            kind: Some(EntryKind::User),
            raw: format!("question {index}"),
            ..Entry::default()
        });
        app.entries.push(Entry {
            kind: Some(EntryKind::Assistant),
            raw: format!("answer {index}\n\nwith a second paragraph for turn {index}"),
            ..Entry::default()
        });
    }
    let (width, height) = (50u16, 9u16);
    let total = transcript::lines(&app.entries, false, width as usize).len();
    assert!(total > height as usize * 3);

    for scroll in [
        None,
        Some(0),
        Some(1),
        Some(total as u16 / 2),
        Some(total as u16 - 1),
        Some(u16::MAX),
    ] {
        app.scroll = scroll;
        let drawn = transcript_rows_on_screen(&mut app, width, height);
        let expected = padded(
            expected_transcript_rows(&mut app, width, height),
            width,
            height,
        );
        assert_eq!(drawn, expected, "scroll {scroll:?}");
        let bottom = total.saturating_sub(height as usize) as u16;
        assert_eq!(app.max_scroll, bottom, "scroll {scroll:?}");
    }

    // A second frame reuses the cache and still draws the same rows.
    app.scroll = Some(5);
    let first = transcript_rows_on_screen(&mut app, width, height);
    let second = transcript_rows_on_screen(&mut app, width, height);
    assert_eq!(first, second);
    assert_eq!(
        first,
        padded(
            expected_transcript_rows(&mut app, width, height),
            width,
            height
        )
    );
}

#[tokio::test]
async fn windowed_transcript_scrolls_through_pending_guidance_rows() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    for index in 0..6 {
        app.push_system(format!("note {index}"));
    }
    app.pending_steers
        .push(otto_core::agent::steering::Message {
            input_provenance: None,
            id: 1,
            text: "queued text".into(),
            status: otto_core::agent::steering::Status::Queued,
            input_id: "input-1".into(),
        });
    let (width, height) = (50u16, 6u16);
    let queued = transcript::lines(
        &[Entry {
            kind: Some(EntryKind::User),
            raw: "[Queued for current turn] queued text".into(),
            ..Entry::default()
        }],
        false,
        width as usize,
    );
    let mut full = transcript::lines(&app.entries, false, width as usize);
    full.push(Line::default());
    full.extend(queued);
    let bottom = full.len().saturating_sub(height as usize);
    for top in [
        None,
        Some(0u16),
        Some(bottom as u16 - 1),
        Some(bottom as u16),
    ] {
        app.scroll = top;
        let start = top.map_or(bottom, |top| top as usize);
        let expected: Vec<String> = full
            .iter()
            .skip(start)
            .take(height as usize)
            .map(line_text)
            .collect();
        assert_eq!(
            transcript_rows_on_screen(&mut app, width, height),
            padded(expected, width, height),
            "scroll {top:?}"
        );
    }
}

#[tokio::test]
async fn empty_transcript_draws_the_startup_logo_and_scrolls_it() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    let (width, height) = (40u16, 3u16);
    app.scroll = None;
    let drawn = transcript_rows_on_screen(&mut app, width, height);
    let logo: Vec<String> = crate::terminal::cli::wordmark::ROWS
        .iter()
        .map(|row| format!("{}{row}", crate::terminal::cli::wordmark::INDENT))
        .collect();
    assert_eq!(
        drawn,
        padded(logo[logo.len() - 3..].to_vec(), width, height)
    );
    app.scroll = Some(0);
    let drawn = transcript_rows_on_screen(&mut app, width, height);
    assert_eq!(drawn, padded(logo[..3].to_vec(), width, height));
}

#[tokio::test]
async fn tool_runs_toggle_through_ctrl_o_without_touching_draft_or_entries() {
    use crossterm::event::{KeyEvent, KeyModifiers};
    use tokio_util::sync::CancellationToken;
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = crate::terminal::tui::app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    app.entries.clear();
    for name in ["read", "grep", "find"] {
        app.entries.push(Entry {
            kind: Some(EntryKind::Tool),
            tool_name: name.into(),
            tool_done: true,
            tool_output: format!("{name} original output"),
            ..Entry::default()
        });
    }
    app.composer.input = "unfinished draft".chars().collect();
    let original = app.entries.clone();
    let key = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
    let cancel = CancellationToken::new();
    for details in [false, true, false] {
        assert_eq!(app.show_details, details);
        let total = transcript::lines(&app.entries, details, 50).len();
        for scroll in [None, Some(0), Some(1), Some(u16::MAX)] {
            app.scroll = scroll;
            assert_eq!(
                transcript_rows_on_screen(&mut app, 50, 4),
                padded(expected_transcript_rows(&mut app, 50, 4), 50, 4)
            );
            assert_eq!(app.max_scroll as usize, total.saturating_sub(4));
        }
        assert_eq!(app.entries, original);
        assert_eq!(
            app.composer.input.iter().collect::<String>(),
            "unfinished draft"
        );
        assert!(app.handle_key(key, &backend, &cancel).is_none());
    }
}
