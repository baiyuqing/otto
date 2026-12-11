//! Step detail pane, full-screen step details and the run information view.
use otto_runtime::workflow::observer::{Node, RunDetail};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::Paragraph,
};

use super::{
    Page,
    activity::{ActivityView, push_activity},
    step::{StepView, push_step_sections},
    text::{
        Clock, fit, format_duration, item_segments, push_wrapped, status_color, status_glyph,
        status_style, text_lines,
    },
};

/// Scroll bounds of the content drawn by one render call, used by PgUp/PgDn.
pub(super) struct ScrollBounds {
    pub(super) max_scroll: u16,
    pub(super) page_rows: u16,
}

/// Rendered content lines per view; further lines are dropped.
pub(super) const MAX_DETAIL_LINES: usize = 1_000;

impl Page {
    pub(super) fn selected_node<'a>(&self, detail: &'a RunDetail) -> Option<&'a Node> {
        let id = self.node.as_ref()?;
        detail.steps.iter().find(|node| &node.id == id)
    }

    /// Renders the selected step into `area` (the right pane or the full body).
    pub(super) fn render_step_detail(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        detail: &RunDetail,
        clock: &Clock,
    ) -> Option<ScrollBounds> {
        let node = self.selected_node(detail)?;
        let lines = step_lines(
            detail,
            node,
            self.step_view(),
            self.activity_view(node),
            clock,
            area.width as usize,
        );
        self.render_scrolled(frame, area, lines)
    }

    pub(super) fn render_run_info(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        detail: &RunDetail,
        clock: &Clock,
    ) -> Option<ScrollBounds> {
        let lines = run_info_lines(detail, clock, area.width as usize);
        self.render_scrolled(frame, area, lines)
    }

    /// Draws `lines` from the current scroll offset and returns the bounds that
    /// the key handler uses for PgUp/PgDn; `None` when `area` is empty.
    fn render_scrolled(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        mut lines: Vec<Line<'static>>,
    ) -> Option<ScrollBounds> {
        if area.width == 0 || area.height == 0 {
            return None;
        }
        lines.truncate(MAX_DETAIL_LINES);
        let max = lines
            .len()
            .saturating_sub(area.height as usize)
            .min(u16::MAX as usize) as u16;
        let top = self.scroll.min(max);
        frame.render_widget(Paragraph::new(lines).scroll((top, 0)), area);
        Some(ScrollBounds {
            max_scroll: max,
            page_rows: area.height.saturating_sub(1).max(1),
        })
    }
}

fn plain() -> Style {
    Style::default()
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn step_lines(
    detail: &RunDetail,
    node: &Node,
    step: StepView<'_>,
    activity: Option<ActivityView<'_>>,
    clock: &Clock,
    width: usize,
) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let color = status_style(&node.status);
    push_wrapped(
        &mut out,
        &[
            (
                format!("{} {}", status_glyph(&node.status), fit(&node.id, 512)),
                color.add_modifier(Modifier::BOLD),
            ),
            (format!("  {}", fit(&node.status, 32)), color),
        ],
        width,
    );
    let mut kind = format!("kind {}", fit(&node.kind, 64));
    if !node.agent.is_empty() {
        kind.push_str(&format!(" · agent {}", fit(&node.agent, 128)));
    }
    push_wrapped(&mut out, &[(kind, plain())], width);
    let mut attempt = format!("attempt {}", node.attempt);
    if node.reused {
        attempt.push_str(" · result reused from the forked run");
    }
    push_wrapped(&mut out, &[(attempt, plain())], width);

    let mut times: Vec<String> = Vec::new();
    match node.started_at.as_deref() {
        None => times.push("not started".to_owned()),
        Some(raw) => {
            if let Some(started) = clock.short(raw) {
                times.push(format!("started {started}"));
            }
        }
    }
    if let Some(finished) = node.finished_at.as_deref().and_then(|raw| clock.short(raw)) {
        times.push(format!("finished {finished}"));
    }
    if let Some(secs) = node.elapsed_secs {
        times.push(format_duration(secs));
    }
    if !times.is_empty() {
        push_wrapped(&mut out, &[(times.join(" · "), plain())], width);
    }

    let status_of = |id: &str| {
        detail
            .steps
            .iter()
            .find(|step| step.id == id)
            .map(|step| step.status.as_str())
            .unwrap_or("")
    };
    let needs = item_segments(node.needs.iter().map(|id| (status_of(id), id.as_str())));
    push_list(&mut out, "needs  ", needs, width);
    let blocks = item_segments(
        detail
            .steps
            .iter()
            .filter(|step| step.needs.contains(&node.id))
            .map(|step| (step.status.as_str(), step.id.as_str())),
    );
    push_list(&mut out, "blocks ", blocks, width);

    if !node.error.is_empty() {
        out.push(Line::default());
        push_wrapped(
            &mut out,
            &[(
                "Error".to_owned(),
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            )],
            width,
        );
        for line in text_lines(&node.error, MAX_DETAIL_LINES) {
            push_wrapped(&mut out, &[(line, plain())], width);
            if out.len() >= MAX_DETAIL_LINES {
                break;
            }
        }
    }
    push_activity(&mut out, activity, width);
    push_step_sections(&mut out, step, clock, width);
    out.truncate(MAX_DETAIL_LINES);
    out
}

fn push_list(out: &mut Vec<Line<'static>>, label: &str, items: Vec<(String, Style)>, width: usize) {
    let mut segments = vec![(label.to_owned(), plain())];
    if items.is_empty() {
        segments.push(("none".to_owned(), dim()));
    } else {
        segments.extend(items);
    }
    push_wrapped(out, &segments, width);
}

fn run_info_lines(detail: &RunDetail, clock: &Clock, width: usize) -> Vec<Line<'static>> {
    let summary = &detail.summary;
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut row = |label: &str, value: String, style: Style| {
        push_wrapped(
            &mut out,
            &[(format!("{label:<12}"), dim()), (value, style)],
            width,
        );
    };
    row("workflow", fit(&summary.workflow, 256), plain());
    row("run id", fit(&summary.id, 128), plain());
    row(
        "status",
        fit(&summary.status, 32),
        Style::default().fg(status_color(&summary.status)),
    );
    row("model", fit(&detail.model, 128), plain());
    row(
        "created",
        clock.full(&summary.created_at).unwrap_or_default(),
        plain(),
    );
    row("elapsed", format_duration(summary.elapsed_secs), plain());
    if let Some(parent) = &detail.forked_from_run_id {
        row("forked from", fit(parent, 128), plain());
    }
    out.push(Line::default());
    push_wrapped(
        &mut out,
        &[(
            "Input".to_owned(),
            Style::default().add_modifier(Modifier::BOLD),
        )],
        width,
    );
    for line in text_lines(&detail.input, MAX_DETAIL_LINES) {
        push_wrapped(&mut out, &[(line, plain())], width);
        if out.len() >= MAX_DETAIL_LINES {
            break;
        }
    }
    if detail.input_truncated {
        push_wrapped(
            &mut out,
            &[("… (first 512 characters)".to_owned(), dim())],
            width,
        );
    }
    out.truncate(MAX_DETAIL_LINES);
    out
}
