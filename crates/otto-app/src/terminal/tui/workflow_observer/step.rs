//! On-demand step detail: read state, fetch decision and the detail sections.
use otto_runtime::workflow::observer::StepDetail;
use ratatui::{
    style::{Color, Modifier, Style},
    text::Line,
};

use super::{
    Page,
    detail::MAX_DETAIL_LINES,
    text::{Clock, fit, format_duration, push_wrapped, status_glyph, status_style, text_lines},
};

/// What the step lane does for the selected step of the selected run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepFetch {
    /// No selected step, or the loaded detail is settled.
    None,
    /// Nothing loaded or failed yet for this (run, step): request immediately.
    Now { run: String, step: String },
    /// Loaded or failed for this (run, step) but not settled: request again
    /// at the refresh interval.
    Refresh { run: String, step: String },
}

/// Result of the last step request. It belongs to one (run, step); when the
/// selection differs from that pair the page behaves as if nothing was loaded.
#[derive(Default)]
pub(super) enum StepRead {
    #[default]
    Idle,
    Loaded {
        run: String,
        step: String,
        detail: Box<StepDetail>,
    },
    Failed {
        run: String,
        step: String,
        message: String,
    },
    NotFound {
        run: String,
        step: String,
    },
}

/// What the detail content shows for the selected step.
pub(super) enum StepView<'a> {
    Loading,
    Loaded(&'a StepDetail),
    Failed(&'a str),
    NotFound,
}

fn is_terminal(status: &str) -> bool {
    matches!(status, "succeeded" | "failed" | "canceled" | "interrupted")
}

impl StepRead {
    fn matches(&self, run: &str, step: &str) -> bool {
        match self {
            StepRead::Idle => false,
            StepRead::Loaded {
                run: r, step: s, ..
            }
            | StepRead::Failed {
                run: r, step: s, ..
            }
            | StepRead::NotFound { run: r, step: s } => r == run && s == step,
        }
    }
}

impl Page {
    /// The selected (run, step) once the run detail is loaded.
    pub(super) fn selected_step_key(&self) -> Option<(&str, &str)> {
        self.detail.as_ref()?;
        Some((self.run.as_deref()?, self.node.as_deref()?))
    }

    pub(crate) fn step_fetch(&self) -> StepFetch {
        let (Some((run, step)), Some(detail)) = (self.selected_step_key(), self.detail.as_ref())
        else {
            return StepFetch::None;
        };
        let Some(node) = self.selected_node(detail) else {
            return StepFetch::None;
        };
        let (run, step) = (run.to_owned(), step.to_owned());
        match &self.step_read {
            StepRead::Loaded { detail: loaded, .. } if self.step_read.matches(&run, &step) => {
                let settled = loaded.attempt == node.attempt
                    && loaded.status == node.status
                    && is_terminal(&node.status);
                if settled {
                    StepFetch::None
                } else {
                    StepFetch::Refresh { run, step }
                }
            }
            StepRead::Failed { .. } | StepRead::NotFound { .. }
                if self.step_read.matches(&run, &step) =>
            {
                StepFetch::Refresh { run, step }
            }
            _ => StepFetch::Now { run, step },
        }
    }

    pub(crate) fn apply_step(&mut self, run: &str, step: &str, detail: Option<StepDetail>) {
        if self.selected_step_key() != Some((run, step)) {
            return;
        }
        let (run, step) = (run.to_owned(), step.to_owned());
        self.step_read = match detail {
            Some(detail) => StepRead::Loaded {
                run,
                step,
                detail: Box::new(detail),
            },
            None => StepRead::NotFound { run, step },
        };
    }

    pub(crate) fn set_step_error(&mut self, run: &str, step: &str, message: String) {
        if self.selected_step_key() != Some((run, step)) {
            return;
        }
        self.step_read = StepRead::Failed {
            run: run.to_owned(),
            step: step.to_owned(),
            message,
        };
    }

    pub(super) fn step_view(&self) -> StepView<'_> {
        let Some((run, step)) = self.selected_step_key() else {
            return StepView::Loading;
        };
        if !self.step_read.matches(run, step) {
            return StepView::Loading;
        }
        match &self.step_read {
            StepRead::Loaded { detail, .. } => StepView::Loaded(detail),
            StepRead::Failed { message, .. } => StepView::Failed(message),
            StepRead::NotFound { .. } => StepView::NotFound,
            StepRead::Idle => StepView::Loading,
        }
    }
}

fn plain() -> Style {
    Style::default()
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn heading(out: &mut Vec<Line<'static>>, title: &str, width: usize) {
    out.push(Line::default());
    push_wrapped(
        out,
        &[(
            title.to_owned(),
            Style::default().add_modifier(Modifier::BOLD),
        )],
        width,
    );
}

/// Text with its line breaks kept, wrapped; at most `MAX_DETAIL_LINES` lines
/// in total, and followed by a note when the server cut the field.
fn push_text(out: &mut Vec<Line<'static>>, text: &str, truncated: bool, width: usize) {
    for line in text_lines(text, MAX_DETAIL_LINES) {
        push_wrapped(out, &[(line, plain())], width);
        if out.len() >= MAX_DETAIL_LINES {
            return;
        }
    }
    if truncated {
        push_wrapped(
            out,
            &[("… (first 2,048 characters)".to_owned(), dim())],
            width,
        );
    }
}

fn approval_color(status: &str) -> Color {
    match status {
        "pending" => Color::Yellow,
        "approved" => Color::Green,
        "rejected" => Color::Red,
        "canceled" => Color::DarkGray,
        _ => Color::White,
    }
}

/// Appends the sections that follow the Error section of the step content.
pub(super) fn push_step_sections(
    out: &mut Vec<Line<'static>>,
    view: StepView<'_>,
    clock: &Clock,
    width: usize,
) {
    let detail = match view {
        StepView::Loading => {
            out.push(Line::default());
            push_wrapped(out, &[("Loading step details…".to_owned(), dim())], width);
            return;
        }
        StepView::Failed(message) => {
            out.push(Line::default());
            let text = format!("Step details unavailable: {}", fit(message, 160));
            push_wrapped(out, &[(text, Style::default().fg(Color::Red))], width);
            return;
        }
        StepView::NotFound => {
            out.push(Line::default());
            push_wrapped(
                out,
                &[(
                    "Step not found".to_owned(),
                    Style::default().fg(Color::Yellow),
                )],
                width,
            );
            return;
        }
        StepView::Loaded(detail) => detail,
    };
    push_attempts(out, detail, clock, width);
    push_approval(out, detail, clock, width);
    if let Some(source) = &detail.source {
        heading(out, "Source", width);
        let run: String = source.run_id.chars().take(12).collect();
        let mut text = format!(
            "result reused from run {run} step {}",
            fit(&source.step_id, 128)
        );
        if let Some(attempt) = source.attempt {
            text.push_str(&format!(" attempt {attempt}"));
        }
        push_wrapped(out, &[(text, plain())], width);
    }
    if !detail.prompt.is_empty() {
        heading(out, "Prompt", width);
        push_text(out, &detail.prompt, detail.prompt_truncated, width);
    }
    if !detail.result.is_empty() {
        heading(out, "Result", width);
        push_text(out, &detail.result, detail.result_truncated, width);
    }
    push_events(out, detail, clock, width);
}

fn push_attempts(out: &mut Vec<Line<'static>>, detail: &StepDetail, clock: &Clock, width: usize) {
    if detail.attempts.is_empty() && !detail.attempts_truncated {
        return;
    }
    heading(out, "Attempts", width);
    if detail.attempts_truncated {
        push_wrapped(
            out,
            &[("earlier attempts not shown".to_owned(), dim())],
            width,
        );
    }
    for attempt in &detail.attempts {
        let mut parts = vec![format!(
            "#{} {}",
            attempt.attempt,
            status_glyph(&attempt.status)
        )];
        if let Some(started) = clock.short(&attempt.started_at) {
            parts.push(started);
        }
        if let Some(secs) = attempt.elapsed_secs {
            parts.push(format_duration(secs));
        }
        push_wrapped(
            out,
            &[(parts.join(" "), status_style(&attempt.status))],
            width,
        );
        let first = text_lines(&attempt.error, 1)
            .into_iter()
            .next()
            .unwrap_or_default();
        if !first.trim().is_empty() {
            push_wrapped(out, &[(format!("  {first}"), plain())], width);
        }
        if out.len() >= MAX_DETAIL_LINES {
            return;
        }
    }
}

fn push_approval(out: &mut Vec<Line<'static>>, detail: &StepDetail, clock: &Clock, width: usize) {
    let Some(approval) = &detail.approval else {
        return;
    };
    heading(out, "Approval", width);
    let mut text = fit(&approval.status, 32);
    if let Some(created) = clock.short(&approval.created_at) {
        text.push_str(&format!(" · requested {created}"));
    }
    if let Some(answered) = approval
        .responded_at
        .as_deref()
        .and_then(|raw| clock.short(raw))
    {
        text.push_str(&format!(" · answered {answered}"));
    }
    push_wrapped(
        out,
        &[(text, Style::default().fg(approval_color(&approval.status)))],
        width,
    );
    push_text(out, &approval.prompt, approval.prompt_truncated, width);
}

fn push_events(out: &mut Vec<Line<'static>>, detail: &StepDetail, clock: &Clock, width: usize) {
    if detail.events.is_empty() && !detail.events_truncated {
        return;
    }
    heading(out, "Events", width);
    if detail.events_truncated {
        push_wrapped(
            out,
            &[("earlier events not shown".to_owned(), dim())],
            width,
        );
    }
    for event in &detail.events {
        let mut parts = Vec::new();
        if let Some(time) = clock.short(&event.occurred_at) {
            parts.push(time);
        }
        parts.push(fit(&event.kind, 64));
        parts.push(fit(&event.status, 32));
        push_wrapped(
            out,
            &[(parts.join(" "), status_style(&event.status))],
            width,
        );
        if out.len() >= MAX_DETAIL_LINES {
            return;
        }
    }
}
