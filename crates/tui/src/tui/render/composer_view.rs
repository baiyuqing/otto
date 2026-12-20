//! Draws the composer: queued-input banner, divider, gutter and the draft.
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, StatefulWidget, Widget};
use unicode_width::UnicodeWidthChar;

use crate::tui::app::App;
use crate::tui::layout::{INPUT_BOX_THRESHOLD, escape_single_line_text};
use crate::tui::render::pinned_input_view::pinned_input_lines;

/// Reserve `❯ ` on the first visible line and align continuation lines with the text.
const COMPOSER_GUTTER: u16 = 2;

/// Two dividers plus the visible wrapped draft.
pub(super) fn composer_height(app: &App, width: u16) -> u16 {
    let (lines, _, _) = composer_lines(
        &app.input,
        app.cursor,
        width.saturating_sub(COMPOSER_GUTTER),
    );
    2 + lines.len().clamp(1, usize::from(INPUT_BOX_THRESHOLD)) as u16
}

pub(super) const QUEUED_BACKGROUND: Color = Color::DarkGray;

pub(crate) fn queued_banner_style() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .bg(QUEUED_BACKGROUND)
        .add_modifier(Modifier::BOLD)
}

/// Banner rows for a banner `width` columns wide that may use at most
/// `max_rows` rows. The pinned input rows take the rows the other lines leave.
pub(super) fn composer_banner_lines(app: &App, width: u16, max_rows: u16) -> Vec<Line<'static>> {
    let style = queued_banner_style();
    let mut lines: Vec<_> = app
        .composer_notice_lines()
        .iter()
        .map(|text| {
            Line::from(vec![
                Span::styled(app.composer_notice_heading(), style),
                Span::styled(escape_single_line_text(text), style),
            ])
            .style(style)
        })
        .collect();
    if app.has_prompt_batch() {
        lines.push(Line::styled("Submitted · Esc to withdraw", style));
    }
    if app.queued_steer.is_some() {
        lines.push(Line::styled(
            "Guidance queued · Ctrl+U recall to edit",
            style,
        ));
    }
    if !app.draft_images.is_empty() {
        let labels = (1..=app.draft_images.len())
            .map(|index| format!("[Image #{index}]"))
            .collect::<Vec<_>>()
            .join(" ");
        lines.insert(
            0,
            Line::styled(
                format!("{labels} · F9 last · Alt+1–4 remove"),
                Style::default().fg(Color::Cyan),
            ),
        );
    }
    if app.new_messages && app.scroll.is_some() {
        lines.insert(
            0,
            Line::styled("◆ NEW MESSAGES BELOW · Ctrl+End to jump to bottom", style),
        );
    }
    let max_rows = usize::from(max_rows);
    lines.truncate(max_rows);
    let free = max_rows - lines.len();
    lines.extend(pinned_input_lines(app, width, free));
    lines
}

/// The notices drawn between the transcript and the composer.
pub(super) struct ComposerBanner {
    pub(super) lines: Vec<Line<'static>>,
}

impl Widget for ComposerBanner {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.height == 0 {
            return;
        }
        Paragraph::new(self.lines)
            .style(queued_banner_style())
            .render(area, buf);
    }
}

/// Lays the composer value out into the rows the box will show, and reports
/// the row/column the caret sits at.
///
/// The composer breaks lines itself rather than handing the value to
/// `Paragraph::wrap`, because the caret has to land on the same grid the
/// text does: `Wrap` breaks on word boundaries, which no arithmetic over
/// the value's prefix can reproduce. Breaking is by display column (a CJK
/// character takes two, a combining mark none) at an explicit `\n` or when
/// the next character would not fit, so every returned line is at most
/// `width` columns wide and `Paragraph` never re-wraps it.
///
/// The caret occupies one column, so it wraps to the next row when it would
/// not fit either; that is also what makes the box grow a row once the value
/// exactly fills the last one.
pub(super) fn composer_lines(input: &[char], cursor: usize, width: u16) -> (Vec<String>, u16, u16) {
    let width = width.max(1) as usize;
    let cursor = cursor.min(input.len());
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut column = 0usize;
    let (mut caret_row, mut caret_column) = (0u16, 0u16);

    for index in 0..=input.len() {
        if index == cursor {
            if column + 1 > width {
                lines.push(std::mem::take(&mut line));
                column = 0;
            }
            caret_row = lines.len() as u16;
            caret_column = column as u16;
        }
        let Some(&ch) = input.get(index) else { break };
        if ch == '\n' {
            lines.push(std::mem::take(&mut line));
            column = 0;
            continue;
        }
        let ch_width = ch.width().unwrap_or(0);
        if column + ch_width > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            column = 0;
        }
        line.push(ch);
        column += ch_width;
    }
    lines.push(line);

    (lines, caret_row, caret_column)
}

pub(super) fn composer_title(app: &App) -> (String, Style) {
    let enter = if !app.draft_images.is_empty()
        && (!app.connected
            || app.busy()
            || app.has_writes()
            || app.queued_input.is_queued()
            || app.queued_steer.is_some())
    {
        "Enter keeps image draft"
    } else if app.composer.input.iter().all(|ch| ch.is_whitespace()) && app.draft_images.is_empty()
    {
        "Enter no action"
    } else if app.composer.input.first() == Some(&'/') {
        "Enter runs command"
    } else if app.busy() {
        "Enter sends guidance"
    } else if app.attached && app.queued_input.is_queued() && app.draft_images.is_empty() {
        "Enter keeps draft"
    } else if !app.attached && (app.has_writes() || app.queued_input.is_queued()) {
        "Enter queues next turn"
    } else {
        "Enter sends"
    };
    let escape = if app.busy() && app.queued_steer.is_some() {
        "Esc delivers guidance now"
    } else if app.busy() {
        "Esc cancels turn"
    } else {
        "Esc no action"
    };
    (
        format!("{enter} · {escape}"),
        Style::default().fg(Color::DarkGray),
    )
}

/// The draft box. The state receives the caret position, or stays `None`
/// when the area leaves no room for the draft.
pub(super) struct ComposerView<'a> {
    pub(super) input: &'a [char],
    pub(super) cursor: usize,
    pub(super) title: String,
    pub(super) title_style: Style,
}

impl StatefulWidget for ComposerView<'_> {
    type State = Option<Position>;

    fn render(self, area: Rect, buf: &mut Buffer, caret: &mut Option<Position>) {
        let dim = Style::default().add_modifier(Modifier::DIM);
        let mut divider = Block::default()
            .borders(Borders::TOP | Borders::BOTTOM)
            .border_style(dim);
        if !self.title.is_empty() {
            divider = divider.title(Span::styled(self.title, self.title_style));
        }
        let draft = divider.inner(area);
        divider.render(area, buf);
        if draft.height == 0 || draft.width <= COMPOSER_GUTTER {
            return;
        }
        Span::styled("❯", dim).render(Rect::new(draft.x, draft.y, COMPOSER_GUTTER, 1), buf);
        let inner = Rect::new(
            draft.x + COMPOSER_GUTTER,
            draft.y,
            draft.width - COMPOSER_GUTTER,
            draft.height,
        );

        let (lines, caret_row, caret_column) = composer_lines(self.input, self.cursor, inner.width);
        let scroll = caret_row.saturating_sub(inner.height.saturating_sub(1));
        Paragraph::new(lines.into_iter().map(Line::raw).collect::<Vec<_>>())
            .scroll((scroll, 0))
            .render(inner, buf);

        *caret = Some(Position::new(
            inner.x + caret_column,
            inner.y + caret_row - scroll,
        ));
    }
}

#[cfg(test)]
mod tests;
