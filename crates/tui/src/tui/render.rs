//! Terminal shell composition; shared widgets render feature surfaces.

use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use super::app::{App, TurnStatus};
use super::layout::{MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH, SIDE_MARGIN};

mod composer_view;
mod footer;
mod inspector_view;
mod pinned_input_view;
mod startup_logo;
mod suggestions;
mod task_panel;
mod transcript_view;

pub(super) use composer_view::queued_banner_style;
use composer_view::{
    ComposerBanner, ComposerView, composer_banner_lines, composer_height, composer_title,
};
use footer::Footer;
use suggestions::Suggestions;
use task_panel::{TaskPanel, panel_row_count, visible_panel_tasks};
pub(crate) use task_panel::{needs_task_clock, plan_line};
use transcript_view::{TranscriptState, TranscriptView, pending_messages};

/// Rows that stay outside the banner: the transcript's one row, the three
/// composer rows, the blank gap and the status line.
const MIN_NON_BANNER_ROWS: u16 = 1 + 3 + 1 + 1;

/// Draws one frame.
pub(crate) fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    app.unread_banner = Rect::default();
    if !matches!(&app.screen, super::app::Screen::Chat)
        || app.has_surface()
        || area.width < MIN_TERMINAL_WIDTH
        || area.height < MIN_TERMINAL_HEIGHT
    {
        app.transcript_selection.reset();
    }
    if area.width < MIN_TERMINAL_WIDTH || area.height < MIN_TERMINAL_HEIGHT {
        frame.render_widget(
            Paragraph::new(format!(
                "Terminal too small: resize to at least {MIN_TERMINAL_WIDTH}x{MIN_TERMINAL_HEIGHT}."
            ))
            .alignment(Alignment::Center),
            area,
        );
        return;
    }
    for surface in app.surfaces.iter_mut() {
        surface.model.transcript(&app.entries);
    }
    let connected = app.connected;
    match &mut app.screen {
        super::app::Screen::Observer => app.observer.draw(frame, area, connected),
        super::app::Screen::Chat => draw_shell(frame, app, area),
    }
    let active = app.active_view().zip(app.surfaces.top());
    if let Some((view, surface)) = active {
        let panel = if surface.model.flow_key() == "session-inspector" {
            area
        } else {
            surface_panel_area(area)
        };
        frame.render_widget(Clear, panel);
        frame.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Cyan))
                .style(if surface.model.flow_key() == "session-inspector" {
                    Style::default()
                } else {
                    Style::default().bg(Color::Black)
                }),
            panel,
        );
        let inner = Rect {
            x: panel.x.saturating_add(1),
            y: panel.y.saturating_add(1),
            width: panel.width.saturating_sub(2),
            height: panel.height.saturating_sub(2),
        };
        let mut geometry = if view.inspector.is_some() {
            inspector_view::draw(frame, inner, &view, &surface.state)
        } else {
            super::widgets::draw_surface(frame, inner, &view, &surface.state)
        };
        geometry.panel = Some(inner);
        app.geometry = geometry;
    }
    // Last, so a selection inside a popup is highlighted over the popup.
    if let Some(selection) = &app.selection {
        selection.highlight(frame.buffer_mut());
    }
}

fn draw_shell(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.width < MIN_TERMINAL_WIDTH || area.height < MIN_TERMINAL_HEIGHT {
        frame.render_widget(
            Paragraph::new(format!(
                "Terminal too small: resize to at least {MIN_TERMINAL_WIDTH}x{MIN_TERMINAL_HEIGHT}."
            ))
            .alignment(Alignment::Center),
            area,
        );
        return;
    }
    let content_area = side_margin(area);
    let footer_height = Footer::new(app).height(content_area.width);
    let extra_footer_rows = footer_height.saturating_sub(1);
    let panel_task_count = visible_panel_tasks(&app.tasks).len();
    let plan = plan_line(&app.info.plan);
    // Borrow the gap below the composer so unread output never costs a transcript row.
    let unread = u16::from(app.new_messages && app.scroll.is_some());
    let banner = ComposerBanner {
        lines: composer_banner_lines(
            app,
            content_area.width,
            content_area
                .height
                .saturating_sub(MIN_NON_BANNER_ROWS + extra_footer_rows - unread),
        ),
    };
    let composer_banner_height = banner.lines.len() as u16;
    let unread = unread.min(composer_banner_height);
    let (composer_height, panel_height) = composer_and_panel_height(
        app,
        content_area.width,
        content_area.height.saturating_sub(extra_footer_rows),
        panel_row_count(panel_task_count) + u16::from(plan.is_some()),
        composer_banner_height - unread,
    );
    let suggestions = app.suggestions();
    let suggestion_height = (suggestions.len() as u16).min(content_area.height.saturating_sub(
        composer_height + panel_height + composer_banner_height + 2 + footer_height - unread,
    ));
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(panel_height),
            Constraint::Length(suggestion_height),
            Constraint::Length(composer_banner_height),
            Constraint::Length(composer_height),
            Constraint::Length(1 - unread),
            Constraint::Length(footer_height),
        ])
        .split(content_area);
    draw_transcript(frame, app, chunks[0]);
    frame.render_widget(
        Suggestions {
            items: &suggestions,
            selected: app.suggestion,
        },
        chunks[2],
    );
    if unread != 0 && chunks[3].height > 0 {
        app.unread_banner = Rect {
            height: 1,
            width: chunks[3].width.min(banner.lines[0].width() as u16),
            ..chunks[3]
        };
    }
    frame.render_widget(banner, chunks[3]);
    let (title, title_style) = composer_title(app);
    let mut caret = None;
    frame.render_stateful_widget(
        ComposerView {
            input: &app.input,
            cursor: app.cursor,
            title,
            title_style,
        },
        chunks[4],
        &mut caret,
    );
    if let Some(position) = caret {
        frame.set_cursor_position(position);
    }
    frame.render_widget(
        TaskPanel {
            plan,
            tasks: visible_panel_tasks(&app.tasks),
            now: chrono::Utc::now(),
        },
        chunks[1],
    );
    frame.render_widget(Footer::new(app), chunks[6]);
}

fn surface_panel_area(area: Rect) -> Rect {
    let width = area.width.saturating_sub(4).clamp(1, 88);
    let wanted_height = (area.height * 7 / 10).max(8);
    let height = area.height.saturating_sub(2).min(wanted_height).max(1);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

fn side_margin(area: Rect) -> Rect {
    if area.width <= SIDE_MARGIN.saturating_mul(2) {
        return area;
    }
    Rect {
        x: area.x + SIDE_MARGIN,
        width: area.width - SIDE_MARGIN * 2,
        ..area
    }
}

/// Splits the height the transcript's guaranteed row and the status line's
/// fixed row leave between the composer and the sub-agent panel, returning
/// `(composer_height, panel_height)`.
///
/// Priority order when space is short: the panel is dropped first (down to
/// 0 rows, from `panel_rows_wanted`); only then shrink the draft viewport,
/// retaining its divider and one editable row. `draw` already refuses to lay out below
/// [`MIN_TERMINAL_HEIGHT`], so `height` here is always at least that.
fn composer_and_panel_height(
    app: &App,
    width: u16,
    height: u16,
    panel_rows_wanted: u16,
    composer_banner_rows: u16,
) -> (u16, u16) {
    let budget = height.saturating_sub(
        1 /* transcript */ + composer_banner_rows + 1 /* blank gap */ + 1, /* status */
    );
    let composer = composer_height(app, width).min(budget).max(3);
    (
        composer,
        panel_rows_wanted.min(budget.saturating_sub(composer)),
    )
}

fn draw_transcript(frame: &mut Frame, app: &mut App, area: Rect) {
    let view = TranscriptView {
        entries: &app.entries,
        show_details: app.show_details,
        pending: pending_messages(app),
        thinking: app.thinking(),
        scroll: app.scroll,
        workspace: &app.info.workspace,
    };
    let mut state = TranscriptState {
        cache: &mut app.transcript_cache,
        max_scroll: &mut app.max_scroll,
        selection: &mut app.transcript_selection,
    };
    frame.render_stateful_widget(view, area, &mut state);
}

/// Spinner frames, in order.
const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// How long one [`SPINNER_FRAMES`] frame is held in both TUI modes.
pub(super) const SPINNER_FRAME: Duration = Duration::from_millis(100);

/// Refresh against time, without replaying stale frames after a slow operation.
pub(super) fn spinner_interval() -> tokio::time::Interval {
    let mut interval = tokio::time::interval(SPINNER_FRAME);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

fn spinner_frame(elapsed: Duration) -> &'static str {
    let frame = elapsed.as_millis() / SPINNER_FRAME.as_millis();
    SPINNER_FRAMES[(frame % SPINNER_FRAMES.len() as u128) as usize]
}

/// Only animated or time-dependent surfaces need timer-driven redraws.
pub(super) fn needs_animation(app: &App) -> bool {
    app.transcript_selection.active()
        || app.busy()
        || app.has_surface()
        || needs_task_clock(&app.tasks)
}

pub(super) fn animation_tick(app: &mut App) -> bool {
    super::transcript_selection::tick(app);
    app.expire_composer_notice() || needs_animation(app)
}

/// The line shown under the transcript while a turn is in flight: the phase
/// (waiting for the model, reasoning, running a tool, a provider retry).
/// Spinner cadence is independent of the current operation's clock.
fn thinking_line(status: &TurnStatus) -> Line<'static> {
    Line::styled(
        format!("{} {}", spinner_frame(status.turn_elapsed), status.phase),
        Style::default().fg(Color::Magenta),
    )
}

// Test-only imports stay below the production code: `tests/tui_boundary.rs`
// scans each file up to its first `#[cfg(test)]`.
#[cfg(test)]
use composer_view::QUEUED_BACKGROUND;
#[cfg(test)]
pub(crate) use footer::footer_text;
#[cfg(test)]
use ratatui::style::Modifier;
#[cfg(test)]
use task_panel::{panel_columns, panel_marker, panel_row_line};
#[cfg(test)]
use unicode_width::UnicodeWidthStr;
#[cfg(test)]
use {
    super::transcript,
    otto_subagent::tasks::{Task, TaskStatus},
};

#[cfg(test)]
mod spinner_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod layout_budget_tests;
