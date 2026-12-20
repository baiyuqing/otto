//! The rows below the transcript: a blank row, then the thinking line.

use std::time::Duration;

use ratatui::buffer::Buffer;

use super::*;
use crate::tui::render::spinner_frame;

fn status() -> TurnStatus {
    TurnStatus {
        phase: "waiting for model".into(),
        turn_elapsed: Duration::ZERO,
    }
}

/// The transcript view drawn into a 40x`height` buffer, following the
/// bottom, one trimmed string per row.
fn drawn(entries: &[Entry], pending: Vec<String>, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, 40, height);
    let mut buffer = Buffer::empty(area);
    let mut cache = RenderCache::default();
    let mut max_scroll = 0;
    let mut selection = TranscriptSelection::default();
    let view = TranscriptView {
        entries,
        show_details: false,
        pending,
        thinking: Some(status()),
        scroll: None,
        workspace: "/work/sample",
    };
    let mut state = TranscriptState {
        cache: &mut cache,
        max_scroll: &mut max_scroll,
        selection: &mut selection,
    };
    view.render(area, &mut buffer, &mut state);
    (0..height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn system(raw: &str) -> Entry {
    Entry {
        id: "e1".into(),
        kind: Some(EntryKind::System),
        raw: raw.into(),
        ..Entry::default()
    }
}

#[test]
fn a_blank_row_separates_the_transcript_from_the_thinking_line() {
    let thinking = format!("{} waiting for model", spinner_frame(Duration::ZERO));
    let rows = drawn(&[system("hello")], Vec::new(), 4);
    assert_eq!(rows, ["✻ hello", "", thinking.as_str(), ""]);
}

#[test]
fn the_start_screen_is_also_separated_from_the_thinking_line() {
    let thinking = format!("{} waiting for model", spinner_frame(Duration::ZERO));
    // The start screen has four rows; the view follows the bottom.
    let rows = drawn(&[], Vec::new(), 2);
    assert_eq!(rows, ["", thinking.as_str()]);
}

#[test]
fn pending_guidance_sits_between_the_transcript_and_the_thinking_line() {
    let thinking = format!("{} waiting for model", spinner_frame(Duration::ZERO));
    let rows = drawn(
        &[system("hello")],
        vec!["[Queued for current turn] next".into()],
        6,
    );
    assert_eq!(
        rows,
        [
            "✻ hello",
            "",
            "❯ [Queued for current turn] next",
            "",
            thinking.as_str(),
            ""
        ]
    );
}
