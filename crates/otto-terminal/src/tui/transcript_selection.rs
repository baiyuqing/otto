//! Drag selection in the cached wrapped transcript, independent of screen scrolling.
use std::cell::{Cell, RefCell};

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
    viewport: Cell<Viewport>,
    drag: RefCell<Option<Drag>>,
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
        self.viewport.get().area
    }

    pub(crate) fn reset(&self) {
        *self.drag.borrow_mut() = None;
    }

    pub(crate) fn viewport(&self, area: Rect, top: usize, rows: usize, details: bool) {
        let old = self.viewport.replace(Viewport {
            area,
            top,
            rows,
            details,
        });
        if old.area.width != area.width || old.details != details || rows < old.rows {
            self.reset();
        }
        if let Some(drag) = self.drag.borrow_mut().as_mut()
            && drag.held
        {
            drag.cursor = self.viewport.get().position(drag.pointer.0, drag.pointer.1);
        }
    }

    pub(crate) fn apply(&self, phase: DragPhase, col: u16, row: u16) -> bool {
        let view = self.viewport.get();
        if phase == DragPhase::Start {
            self.reset();
            if !view.area.contains((col, row).into())
                || view.rows == 0
                || view.top + usize::from(row - view.area.y) >= view.rows
            {
                return false;
            }
            let position = view.position(col, row);
            *self.drag.borrow_mut() = Some(Drag {
                anchor: position,
                cursor: position,
                pointer: (col, row),
                held: true,
            });
        } else {
            let mut state = self.drag.borrow_mut();
            let Some(drag) = state.as_mut() else {
                return false;
            };
            drag.pointer = (col, row);
            drag.cursor = view.position(col, row);
            drag.held = phase != DragPhase::End;
            if phase == DragPhase::End && drag.anchor == drag.cursor {
                *state = None;
            }
        }
        true
    }

    pub(crate) fn active(&self) -> bool {
        self.drag.borrow().is_some_and(|drag| drag.held)
    }

    pub(crate) fn highlight(&self, buffer: &mut Buffer) {
        let Some(drag) = *self.drag.borrow() else {
            return;
        };
        let view = self.viewport.get();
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
        let drag = (*self.drag.borrow())?;
        if drag.anchor == drag.cursor {
            return None;
        }
        let (start, end) = bounds(drag);
        let width = self.viewport.get().area.width;
        let rows = app
            .transcript_cache
            .borrow()
            .rows(start.1..end.1.saturating_add(1));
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
    let Some(drag) = *state.drag.borrow() else {
        return;
    };
    if !drag.held {
        return;
    }
    let view = state.viewport.get();
    let top = app.scroll.unwrap_or(app.max_scroll.get());
    if drag.pointer.1 <= view.area.top() {
        app.scroll = Some(top.saturating_sub(1));
    } else if drag.pointer.1 >= view.area.bottom().saturating_sub(1) {
        app.scroll = Some(top.saturating_add(1).min(app.max_scroll.get()));
    }
}
