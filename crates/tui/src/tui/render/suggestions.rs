//! Draws the command completion list above the composer.
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, StatefulWidget, Widget};

use crate::tui::commands::Completion;

/// The command list drawn above the queued banner and composer while the value
/// being typed is a command prefix, with [`crate::tui::app::App::suggestion`]'s row
/// highlighted.
///
/// A [`List`] rather than a [`Paragraph`] so that ratatui's own [`ListState`]
/// scrolls the selected row into view when the match list is longer than the
/// rows [`super::draw`] could give the panel.
pub(super) struct Suggestions<'a> {
    pub(super) items: &'a [Completion],
    pub(super) selected: usize,
}

impl Widget for Suggestions<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let suggestions = self.items;
        if area.height == 0 || suggestions.is_empty() {
            return;
        }
        let items: Vec<ListItem> = suggestions
            .iter()
            .map(|command| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{:<12}", command.replacement),
                        Style::default().fg(Color::Cyan),
                    ),
                    Span::styled(
                        &command.description,
                        Style::default().add_modifier(Modifier::DIM),
                    ),
                ]))
            })
            .collect();
        let list =
            List::new(items).highlight_style(Style::default().add_modifier(Modifier::REVERSED));
        let mut state =
            ListState::default().with_selected(Some(self.selected.min(suggestions.len() - 1)));
        StatefulWidget::render(list, area, buf, &mut state);
    }
}

#[cfg(test)]
mod empty_list_tests;
