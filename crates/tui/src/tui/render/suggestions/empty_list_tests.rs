//! Tests for the completion list with no matches.

use super::Suggestions;
use crate::tui::commands::Completion;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;

#[test]
fn an_empty_match_list_draws_nothing() {
    let area = Rect::new(0, 0, 20, 3);
    let mut buffer = Buffer::empty(area);
    Suggestions {
        items: &[],
        selected: 0,
    }
    .render(area, &mut buffer);
    assert_eq!(buffer, Buffer::empty(area));
}

#[test]
fn a_selection_past_the_last_match_highlights_the_last_match() {
    let items = [
        Completion {
            replacement: "/help".into(),
            description: "show help".into(),
        },
        Completion {
            replacement: "/exit".into(),
            description: "leave".into(),
        },
    ];
    let area = Rect::new(0, 0, 30, 2);
    let mut buffer = Buffer::empty(area);
    Suggestions {
        items: &items,
        selected: 5,
    }
    .render(area, &mut buffer);
    let row = |y: u16| -> String { (0..30).map(|x| buffer[(x, y)].symbol()).collect() };
    assert_eq!(row(0).trim_end(), "/help       show help");
    assert_eq!(row(1).trim_end(), "/exit       leave");
    let reversed = |y: u16| {
        buffer[(0, y)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    };
    assert!(!reversed(0));
    assert!(reversed(1));
}
