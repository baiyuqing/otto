//! Draws the plan summary line and the sub-agent task rows below the composer.
use chrono::{DateTime, Utc};
use otto_core::duration_text::round_to_seconds;
use otto_subagent::format::one_line;
use otto_subagent::tasks::{Task, TaskStatus};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::tui::layout::{escape_single_line_text, format_token_count};

/// Sub-agent tasks the panel shows: queued or running, in registry order.
/// A finished task (succeeded, failed, canceled) never appears here.
pub(super) fn visible_panel_tasks(tasks: &[Task]) -> Vec<&Task> {
    tasks
        .iter()
        .filter(|task| matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
        .collect()
}

/// The panel's row count for `visible_count` eligible tasks: 0 with none,
/// otherwise up to 4 (the 4th row becomes a "+N more" summary once there are
/// more than 4).
pub(super) fn panel_row_count(visible_count: usize) -> u16 {
    visible_count.min(4) as u16
}

/// The one-line plan summary above the sub-agent panel, `Plan 2/5 · <step in
/// progress>`, or `None` with no plan.
pub(crate) fn plan_line(steps: &[otto_transcript::PlanStep]) -> Option<String> {
    use otto_transcript::PlanStatus;
    if steps.is_empty() {
        return None;
    }
    let completed = steps
        .iter()
        .filter(|step| step.status == PlanStatus::Completed)
        .count();
    let mut line = format!("Plan {completed}/{}", steps.len());
    if let Some(step) = steps
        .iter()
        .find(|step| step.status == PlanStatus::InProgress)
    {
        line.push_str(" · ");
        line.push_str(&step.text);
    }
    Some(line)
}

/// Whether the sub-agent panel needs a periodic redraw to keep its elapsed
/// times current: true iff at least one task is queued or running. Both
/// event loops use this to redraw on the spinner cadence while tasks remain.
pub(crate) fn needs_task_clock(tasks: &[Task]) -> bool {
    !visible_panel_tasks(tasks).is_empty()
}

/// The sub-agent panel below the composer: an optional plan line, then one
/// row per queued/running task in registry order, capped at 4 rows with a
/// "+N more" row once there are more. Reads only the `tasks` snapshot
/// [`App::refresh_tasks`] already took, so drawing performs no lock or query.
pub(super) struct TaskPanel<'a> {
    pub(super) plan: Option<String>,
    pub(super) tasks: Vec<&'a Task>,
    /// Read once when the panel is built; running markers and elapsed times
    /// are computed against it.
    pub(super) now: DateTime<Utc>,
}

impl Widget for TaskPanel<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let mut area = area;
        if let Some(plan) = self.plan
            && area.height > 0
        {
            Paragraph::new(Line::styled(
                plan,
                Style::default().add_modifier(Modifier::DIM),
            ))
            .render(Rect { height: 1, ..area }, buf);
            area.y += 1;
            area.height -= 1;
        }
        let tasks = &self.tasks;
        if area.height == 0 || tasks.is_empty() {
            return;
        }
        let now = self.now;
        let shown = tasks.len().min(4);
        let overflow = tasks.len() > 4;
        let rows = if overflow { 3 } else { shown };
        let columns = panel_columns(&tasks[..rows]);
        let mut lines: Vec<Line<'static>> = tasks[..rows]
            .iter()
            .map(|task| panel_row_line(task, now, area.width, columns))
            .collect();
        if overflow {
            lines.push(Line::styled(
                format!("+{} more", tasks.len() - rows),
                Style::default().add_modifier(Modifier::DIM),
            ));
        }
        Paragraph::new(lines).render(area, buf);
    }
}

#[derive(Clone, Copy)]
pub(super) struct PanelColumns {
    name: usize,
    model: usize,
}

pub(super) fn panel_columns(tasks: &[&Task]) -> PanelColumns {
    PanelColumns {
        name: tasks
            .iter()
            .map(|task| UnicodeWidthStr::width(panel_name(task)))
            .max()
            .unwrap_or_default(),
        model: tasks
            .iter()
            .map(|task| UnicodeWidthStr::width(panel_model(task).as_str()))
            .max()
            .unwrap_or_default(),
    }
}

fn panel_name(task: &Task) -> &str {
    [task.name.as_str(), task.agent.as_str()]
        .into_iter()
        .find(|label| !label.is_empty())
        .unwrap_or("default")
}

fn panel_model(task: &Task) -> String {
    if task.model.is_empty() {
        "?".to_string()
    } else {
        escape_single_line_text(&task.model)
    }
}

/// One panel row: status, task id, name, model, live input/output tokens,
/// elapsed time, and description. Columns expand to their longest visible
/// value; only the trailing description is clipped to the terminal width.
pub(super) fn panel_row_line(
    task: &Task,
    now: DateTime<Utc>,
    width: u16,
    columns: PanelColumns,
) -> Line<'static> {
    let marker = panel_marker(task, now);
    let name = panel_name(task);
    let model = panel_model(task);
    let (input_tokens, output_tokens) = if task.usage_present {
        (
            format_token_count(task.usage.input_tokens),
            format_token_count(task.usage.output_tokens),
        )
    } else {
        ("-".to_string(), "-".to_string())
    };
    let elapsed = panel_elapsed(task, now);
    let prefix = format!(
        "{marker} {} {} {} in:{} out:{} {}  ",
        fit_column(&task.id, 4, Alignment::Left),
        fit_column(name, columns.name, Alignment::Left),
        fit_column(&model, columns.model, Alignment::Left),
        fit_column(&input_tokens, 6, Alignment::Right),
        fit_column(&output_tokens, 6, Alignment::Right),
        fit_column(&elapsed, 6, Alignment::Right),
    );
    let remaining = (width as usize).saturating_sub(UnicodeWidthStr::width(prefix.as_str()));
    let description = truncate_to_width(
        &escape_single_line_text(&one_line(&task.description)),
        remaining,
    );
    Line::raw(format!("{prefix}{description}"))
}

/// A running task's marker animates through [`super::SPINNER_FRAMES`] on the same
/// cadence as the transcript's thinking line; a queued task gets a fixed,
/// visually distinct marker instead.
pub(super) fn panel_marker(task: &Task, now: DateTime<Utc>) -> &'static str {
    match (task.status, task.started_at) {
        (TaskStatus::Running, Some(started)) => {
            let elapsed = now
                .signed_duration_since(started)
                .to_std()
                .unwrap_or_default();
            super::spinner_frame(elapsed)
        }
        (TaskStatus::Running, None) => super::SPINNER_FRAMES[0],
        _ => "○",
    }
}

/// `now - started_at` for a running task, `now - created_at` for a queued
/// one, using the shared duration rounding policy.
fn panel_elapsed(task: &Task, now: DateTime<Utc>) -> String {
    let start = match task.status {
        TaskStatus::Running => task.started_at,
        _ => task.created_at,
    };
    match start {
        Some(start) => round_to_seconds(now.signed_duration_since(start)),
        None => "0s".to_string(),
    }
}

/// Truncates `value` to at most `max_width` display columns, breaking
/// between characters rather than mid-character. No ellipsis: the panel row
/// is meant to be scanned, not read in full, and ratatui would clip an
/// over-width line the same way regardless.
fn truncate_to_width(value: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut width = 0usize;
    for ch in value.chars() {
        let ch_width = ch.width().unwrap_or(0);
        if width + ch_width > max_width {
            break;
        }
        out.push(ch);
        width += ch_width;
    }
    out
}

fn fit_column(value: &str, width: usize, alignment: Alignment) -> String {
    let padding = " ".repeat(width.saturating_sub(UnicodeWidthStr::width(value)));
    match alignment {
        Alignment::Right => format!("{padding}{value}"),
        _ => format!("{value}{padding}"),
    }
}

#[cfg(test)]
#[path = "task_panel_tests.rs"]
mod tests;
