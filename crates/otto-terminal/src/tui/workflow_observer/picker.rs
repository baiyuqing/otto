//! Run picker: key handling and rows.
use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Span,
};

use super::{
    ACCENT, Action, Page, ReadState, View,
    text::{Clock, fit, format_duration, pad, put, put_line, status_glyph, status_style},
};

impl Page {
    pub(super) fn picker_key(&mut self, key: KeyCode) -> Action {
        match key {
            KeyCode::Esc => self.set_view(View::Graph),
            KeyCode::Up | KeyCode::Char('k') => {
                self.picker_index = self.picker_index.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.picker_index = (self.picker_index + 1).min(self.runs.len().saturating_sub(1));
            }
            KeyCode::Enter => {
                self.set_view(View::Graph);
                if let Some(run) = self.runs.get(self.picker_index)
                    && self.run.as_deref() != Some(&run.id)
                {
                    self.run = Some(run.id.clone());
                    self.detail = None;
                    self.node = None;
                    self.scroll = 0;
                    self.omitted_nodes = 0;
                    self.read = ReadState::Loading;
                    return Action::Refresh;
                }
            }
            _ => {}
        }
        Action::None
    }

    pub(super) fn render_picker(&self, frame: &mut Frame<'_>, area: Rect, clock: &Clock) {
        put(
            frame,
            area,
            0,
            0,
            "Runs · Enter select · Esc cancel",
            ACCENT,
            false,
        );
        if self.runs.is_empty() {
            put(
                frame,
                area,
                0,
                1,
                "No runs available.",
                Color::DarkGray,
                false,
            );
            return;
        }
        let available = (area.height as usize).saturating_sub(1);
        let start = self
            .picker_index
            .saturating_sub(available.saturating_sub(1));
        for (row, run) in self.runs.iter().skip(start).take(available).enumerate() {
            let selected = start + row == self.picker_index;
            let text_style = if selected {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            let created = clock.short(&run.created_at).unwrap_or_default();
            let text = format!(
                "{} {} {} {}",
                pad(&fit(&run.workflow, 32), 32),
                pad(&fit(&run.id, 12), 12),
                pad(&created, 11),
                format_duration(run.elapsed_secs)
            );
            put_line(
                frame,
                area,
                0,
                1 + row as u16,
                vec![
                    Span::styled(if selected { "› " } else { "  " }, text_style),
                    Span::styled(
                        format!("{} ", status_glyph(&run.status)),
                        status_style(&run.status),
                    ),
                    Span::styled(text, text_style),
                ],
            );
        }
    }
}
