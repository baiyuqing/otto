//! Drag selection in the cached wrapped transcript, independent of screen scrolling.
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    widgets::{Paragraph, Widget},
};

use super::{
    app::App,
    selection::{DragPhase, Selection},
};

#[derive(Clone, Copy, Default)]
struct Viewport {
    area: Rect,
    top: usize,
    rows: usize,
    details: bool,
}

#[derive(Clone, Copy)]
struct Drag {
    anchor: (u16, usize),
    cursor: (u16, usize),
    pointer: (u16, u16),
    held: bool,
}

#[derive(Default)]
pub(crate) struct TranscriptSelection {
    viewport: Viewport,
    drag: Option<Drag>,
}

impl Viewport {
    fn position(self, col: u16, row: u16) -> (u16, usize) {
        let col = col.clamp(self.area.left(), self.area.right().saturating_sub(1));
        let row = row.clamp(self.area.top(), self.area.bottom().saturating_sub(1));
        (
            col - self.area.x,
            (self.top + usize::from(row - self.area.y)).min(self.rows.saturating_sub(1)),
        )
    }
}

impl TranscriptSelection {
    #[cfg(test)]
    pub(crate) fn area(&self) -> Rect {
        self.viewport.area
    }

    /// Hit-test the last rendered viewport, never arbitrary transcript/output text.
    pub(crate) fn tool_hint_at(&self, app: &App, col: u16, row: u16) -> bool {
        let view = self.viewport;
        if !view.area.contains((col, row).into()) || view.rows == 0 {
            return false;
        }
        let index = view.top + usize::from(row - view.area.y);
        index < view.rows
            && super::transcript::tool_hint_at(
                &app.transcript_cache,
                &app.entries,
                view.details,
                index,
                usize::from(col - view.area.x),
            )
    }

    pub(super) fn link_at(&self, app: &App, col: u16, row: u16) -> Option<String> {
        let view = self.viewport;
        if !view.area.contains((col, row).into()) {
            return None;
        }
        let index = view.top + usize::from(row - view.area.y);
        app.transcript_cache
            .link_at(index, usize::from(col - view.area.x))
    }

    pub(crate) fn reset(&mut self) {
        self.drag = None;
    }

    pub(crate) fn viewport(&mut self, area: Rect, top: usize, rows: usize, details: bool) {
        let old = std::mem::replace(
            &mut self.viewport,
            Viewport {
                area,
                top,
                rows,
                details,
            },
        );
        if old.area.width != area.width || old.details != details || rows < old.rows {
            self.reset();
        }
        if let Some(drag) = self.drag.as_mut()
            && drag.held
        {
            drag.cursor = self.viewport.position(drag.pointer.0, drag.pointer.1);
        }
    }

    pub(crate) fn apply(&mut self, phase: DragPhase, col: u16, row: u16) -> bool {
        let view = self.viewport;
        if phase == DragPhase::Start {
            self.reset();
            if !view.area.contains((col, row).into())
                || view.rows == 0
                || view.top + usize::from(row - view.area.y) >= view.rows
            {
                return false;
            }
            let position = view.position(col, row);
            self.drag = Some(Drag {
                anchor: position,
                cursor: position,
                pointer: (col, row),
                held: true,
            });
        } else {
            let Some(drag) = self.drag.as_mut() else {
                return false;
            };
            drag.pointer = (col, row);
            drag.cursor = view.position(col, row);
            drag.held = phase != DragPhase::End;
            if phase == DragPhase::End && drag.anchor == drag.cursor {
                self.drag = None;
            }
        }
        true
    }

    pub(crate) fn active(&self) -> bool {
        self.drag.is_some_and(|drag| drag.held)
    }

    pub(crate) fn highlight(&self, buffer: &mut Buffer) {
        let Some(drag) = self.drag else {
            return;
        };
        let view = self.viewport;
        let (start, end) = bounds(drag);
        for y in view.area.top()..view.area.bottom() {
            let row = view.top + usize::from(y - view.area.y);
            for x in view.area.left()..view.area.right() {
                let position = (row, x - view.area.x);
                if row < view.rows
                    && (start.1, start.0) <= position
                    && position <= (end.1, end.0)
                    && let Some(cell) = buffer.cell_mut((x, y))
                {
                    cell.modifier |= ratatui::style::Modifier::REVERSED;
                }
            }
        }
    }

    pub(crate) fn text(&self, app: &App) -> Option<String> {
        let drag = self.drag?;
        if drag.anchor == drag.cursor {
            return None;
        }
        let (start, end) = bounds(drag);
        let width = self.viewport.area.width;
        let rows = app.transcript_cache.rows(start.1..end.1.saturating_add(1));
        let mut lines = Vec::new();
        for (index, line) in rows.into_iter().enumerate() {
            let mut buffer = Buffer::empty(Rect::new(0, 0, width, 1));
            Paragraph::new(line).render(buffer.area, &mut buffer);
            let first = if index == 0 { start.0 } else { 0 };
            let last = if start.1 + index == end.1 {
                end.0
            } else {
                width.saturating_sub(1)
            };
            let mut selection = Selection::new(first, 0);
            selection.extend(last, 0);
            lines.push(selection.text(&buffer));
        }
        Some(lines.join("\n"))
    }
}

fn bounds(drag: Drag) -> ((u16, usize), (u16, usize)) {
    if (drag.anchor.1, drag.anchor.0) <= (drag.cursor.1, drag.cursor.0) {
        (drag.anchor, drag.cursor)
    } else {
        (drag.cursor, drag.anchor)
    }
}

/// Called by the shared animation predicate in idle, attached and active-turn loops.
/// The next frame maps the stationary pointer into the newly scrolled viewport.
pub(crate) fn tick(app: &mut App) {
    if matches!(&app.screen, super::app::Screen::Observer) || app.has_surface() {
        app.transcript_selection.reset();
        return;
    }
    let state = &app.transcript_selection;
    let Some(drag) = state.drag else {
        return;
    };
    if !drag.held {
        return;
    }
    let view = state.viewport;
    let top = app.scroll.unwrap_or(app.max_scroll);
    if drag.pointer.1 <= view.area.top() {
        app.scroll = Some(top.saturating_sub(1));
    } else if drag.pointer.1 >= view.area.bottom().saturating_sub(1) {
        app.scroll = Some(top.saturating_add(1).min(app.max_scroll));
    }
}

#[cfg(test)]
mod viewport_tests;
