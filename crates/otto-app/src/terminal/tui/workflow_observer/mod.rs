//! Read-only workflow DAG presentation. The caller owns fetching and polling.

use crossterm::event::KeyCode;
use otto_runtime::workflow::observer::{Node, RunDetail, RunList, RunSummary};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Span,
    widgets::Clear,
};

mod activity;
mod detail;
mod graph;
mod picker;
mod step;
mod text;
mod timeline;

#[cfg(test)]
mod tests;

pub(crate) use step::StepFetch;
use text::{Clock, fit, format_duration, put, put_line, status_color, status_glyph};
pub(crate) use timeline::TimelineFetch;

const ACCENT: Color = Color::Cyan;
const MAX_RUNS: usize = 256;
const MAX_NODES: usize = 512;
/// Terminal width from which the graph view shows the step detail pane.
const SPLIT_MIN_WIDTH: u16 = 120;
const PANE_MIN_WIDTH: u16 = 44;
const PANE_MAX_WIDTH: u16 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    Close,
    Refresh,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    #[default]
    Graph,
    /// Full-screen details of the selected step.
    Details,
    Picker,
    RunInfo,
    /// Event timeline of the selected run.
    Timeline,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
enum ReadState {
    #[default]
    Initial,
    Loading,
    Ready,
    /// The server reported the selected run as not found.
    NotFound,
    Failed(String),
}

#[derive(Default)]
pub(crate) struct Page {
    runs: Vec<RunSummary>,
    detail: Option<RunDetail>,
    run: Option<String>,
    node: Option<String>,
    view: View,
    picker_index: usize,
    read: ReadState,
    omitted_runs: usize,
    omitted_nodes: usize,
    runs_truncated: bool,
    /// Scroll offset of the detail content; clamped to `max_scroll` at render time.
    scroll: u16,
    max_scroll: u16,
    page_rows: u16,
    step_read: step::StepRead,
    transcript_read: activity::TranscriptRead,
    timeline: timeline::Timeline,
}

impl Page {
    pub(crate) fn apply_runs(&mut self, list: RunList) {
        self.omitted_runs = list.runs.len().saturating_sub(MAX_RUNS);
        self.runs_truncated = list.truncated;
        self.runs = list.runs.into_iter().take(MAX_RUNS).collect();
        if self.runs.is_empty() {
            self.run = None;
            self.node = None;
            self.detail = None;
            self.scroll = 0;
            self.omitted_nodes = 0;
            self.view = View::Graph;
        } else if self.run.is_none() {
            self.run = initial_run(&self.runs);
            self.node = None;
            self.detail = None;
            self.scroll = 0;
        }
        if self.read != ReadState::NotFound {
            self.read = if self.run.is_some() && self.detail.is_none() {
                ReadState::Loading
            } else {
                ReadState::Ready
            };
        }
        self.picker_index = self
            .runs
            .iter()
            .position(|r| Some(&r.id) == self.run.as_ref())
            .unwrap_or_else(|| self.picker_index.min(self.runs.len().saturating_sub(1)));
    }

    pub(crate) fn apply_detail(&mut self, run: &str, detail: Option<RunDetail>) {
        if self.run.as_deref() != Some(run) {
            return;
        }
        let Some(mut detail) = detail else {
            self.detail = None;
            self.node = None;
            self.scroll = 0;
            self.omitted_nodes = 0;
            self.read = ReadState::NotFound;
            if self.view != View::Picker {
                self.view = View::Graph;
            }
            return;
        };
        self.omitted_nodes = detail.steps.len().saturating_sub(MAX_NODES);
        detail.steps.truncate(MAX_NODES);
        self.read = ReadState::Ready;
        let valid = self
            .node
            .as_ref()
            .is_some_and(|id| detail.steps.iter().any(|n| &n.id == id));
        if !valid {
            self.node = None;
            self.select_node(initial_node(&detail.steps));
            if self.view == View::Details {
                self.view = View::Graph;
            }
        }
        self.detail = Some(detail);
    }

    pub(crate) fn selected_run(&self) -> Option<String> {
        self.run.clone()
    }

    pub(crate) fn set_error(&mut self, message: String) {
        self.read = ReadState::Failed(message);
    }

    fn select_node(&mut self, id: Option<String>) {
        if self.node != id {
            self.node = id;
            self.scroll = 0;
        }
    }

    fn set_view(&mut self, view: View) {
        self.view = view;
        self.scroll = 0;
    }

    pub(crate) fn key(&mut self, key: KeyCode) -> Action {
        if self.view == View::Picker {
            return self.picker_key(key);
        }
        match key {
            KeyCode::Esc if self.view == View::Graph => return Action::Close,
            KeyCode::Esc => self.set_view(View::Graph),
            KeyCode::Char('r') => {
                if let Some(i) = self
                    .runs
                    .iter()
                    .position(|r| Some(&r.id) == self.run.as_ref())
                {
                    self.picker_index = i;
                }
                self.set_view(View::Picker);
            }
            KeyCode::Char('i') if self.detail.is_some() && self.view != View::RunInfo => {
                self.set_view(View::RunInfo);
            }
            KeyCode::Char('t')
                if self.run.is_some()
                    && matches!(self.view, View::Graph | View::Details | View::RunInfo) =>
            {
                self.set_view(View::Timeline);
                self.open_timeline();
            }
            KeyCode::Enter if self.view == View::Graph => {
                if self.node.is_some() && self.detail.is_some() {
                    self.set_view(View::Details);
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                if self.view == View::Graph =>
            {
                self.navigate(key);
            }
            KeyCode::PageUp if self.view == View::Timeline => self.scroll_timeline(false),
            KeyCode::PageDown if self.view == View::Timeline => self.scroll_timeline(true),
            KeyCode::PageUp => self.scroll_page(false),
            KeyCode::PageDown => self.scroll_page(true),
            _ => {}
        }
        Action::None
    }

    fn scroll_page(&mut self, down: bool) {
        let rows = self.page_rows.max(1);
        let max = self.max_scroll;
        self.scroll = if down {
            self.scroll.saturating_add(rows).min(max)
        } else {
            self.scroll.min(max).saturating_sub(rows)
        };
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect) {
        self.render_at(frame, area, &Clock::system());
    }

    fn render_at(&mut self, frame: &mut Frame<'_>, area: Rect, clock: &Clock) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        frame.render_widget(Clear, area);
        self.max_scroll = 0;
        self.page_rows = 1;
        let wide = area.width >= SPLIT_MIN_WIDTH;
        self.render_header(frame, area, clock, wide);
        let mut top: u16 = 2;
        match &self.read {
            ReadState::Failed(error) => {
                let text = format!("Error (showing last data): {}", fit(error, 160));
                put(frame, area, 0, top, &text, Color::Red, false);
                top += 1;
            }
            ReadState::Initial | ReadState::Loading => {
                put(
                    frame,
                    area,
                    0,
                    top,
                    "Loading workflow…",
                    Color::DarkGray,
                    false,
                );
                top += 1;
            }
            ReadState::NotFound => {
                put(frame, area, 0, top, "Run not found", Color::Yellow, false);
                top += 1;
            }
            ReadState::Ready => {}
        }
        let notice = self.bottom_notice();
        let notice_rows = u16::from(notice.is_some() && area.height > 2);
        let top = top.min(area.height);
        let body = Rect::new(
            area.x,
            area.y.saturating_add(top),
            area.width,
            area.height.saturating_sub(top).saturating_sub(notice_rows),
        );
        if body.height > 0 {
            self.render_body(frame, body, clock);
        }
        if let (Some(notice), true) = (notice, notice_rows > 0) {
            put(
                frame,
                area,
                0,
                area.height - 1,
                &notice,
                Color::DarkGray,
                false,
            );
        }
    }

    fn render_body(&mut self, frame: &mut Frame<'_>, body: Rect, clock: &Clock) {
        if self.view == View::Picker {
            self.render_picker(frame, body, clock);
            return;
        }
        if self.view == View::Timeline {
            self.render_timeline(frame, body, clock);
            return;
        }
        let Some(detail) = &self.detail else {
            if self.run.is_none() && matches!(self.read, ReadState::Ready | ReadState::Failed(_)) {
                put(
                    frame,
                    body,
                    0,
                    0,
                    "No runs yet. Press r to browse runs.",
                    Color::DarkGray,
                    false,
                );
            }
            return;
        };
        // The detail views return the scroll bounds of the content they drew;
        // `detail` borrows `self`, so the bounds are stored after its last use.
        let mut bounds = None;
        if self.view == View::RunInfo {
            bounds = self.render_run_info(frame, body, detail, clock);
        } else if detail.steps.is_empty() {
            put(
                frame,
                body,
                0,
                0,
                "No steps in this run.",
                Color::DarkGray,
                false,
            );
        } else if self.view == View::Details {
            bounds = self.render_step_detail(frame, body, detail, clock);
        } else if body.width >= SPLIT_MIN_WIDTH {
            let pane = (u32::from(body.width) / 3) as u16;
            let pane = pane.clamp(PANE_MIN_WIDTH, PANE_MAX_WIDTH);
            let graph_width = body.width - pane - 1;
            let graph_area = Rect::new(body.x, body.y, graph_width, body.height);
            self.render_graph(frame, graph_area, detail);
            let separator = Style::default().fg(Color::DarkGray);
            for y in 0..body.height {
                text::put_style(frame, body, graph_width, y, "│", separator);
            }
            let pane_area = Rect::new(body.x + graph_width + 1, body.y, pane, body.height);
            bounds = self.render_step_detail(frame, pane_area, detail, clock);
        } else {
            self.render_graph(frame, body, detail);
        }
        if let Some(bounds) = bounds {
            self.max_scroll = bounds.max_scroll;
            self.page_rows = bounds.page_rows;
        }
    }

    /// Notice on the last row about lists that were cut by a limit.
    fn bottom_notice(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.omitted_runs > 0 {
            parts.push(format!(
                "Showing first {MAX_RUNS} runs ({} omitted)",
                self.omitted_runs
            ));
        }
        if self.runs_truncated {
            parts.push("Older runs not shown".to_owned());
        }
        if self.omitted_nodes > 0 {
            parts.push(format!(
                "Graph shows first {MAX_NODES} steps ({} omitted)",
                self.omitted_nodes
            ));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    fn hints(&self, wide: bool) -> &'static str {
        match self.view {
            View::Graph if wide => {
                "←/→ deps  ↑/↓ peers  Enter detail  PgUp/PgDn scroll  t events  i run  r runs  Esc back"
            }
            View::Graph => "←/→ deps  ↑/↓ peers  Enter detail  t events  i run  r runs  Esc back",
            View::Details => "PgUp/PgDn scroll  t events  i run  r runs  Esc back",
            View::RunInfo => "PgUp/PgDn scroll  t events  r runs  Esc back",
            View::Timeline => "PgUp/PgDn scroll  Esc back",
            View::Picker => "↑/↓ select  Enter open  Esc cancel",
        }
    }

    fn render_header(&self, frame: &mut Frame<'_>, area: Rect, clock: &Clock, wide: bool) {
        let summary = self.detail.as_ref().map(|d| &d.summary).or_else(|| {
            self.run
                .as_ref()
                .and_then(|id| self.runs.iter().find(|r| &r.id == id))
        });
        let dim = Style::default().fg(Color::DarkGray);
        let hints = self.hints(wide);
        let Some(summary) = summary else {
            put(frame, area, 0, 0, "Workflows", ACCENT, true);
            put(frame, area, 0, 1, hints, Color::DarkGray, false);
            return;
        };
        let sep = || Span::styled(" · ", dim);
        let mut spans = vec![
            Span::styled(
                fit(&summary.workflow, 48),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            sep(),
            Span::raw(fit(&summary.id, 36)),
            sep(),
            Span::styled(
                fit(&summary.status, 24),
                Style::default().fg(status_color(&summary.status)),
            ),
        ];
        if let Some(started) = clock.short(&summary.created_at) {
            spans.push(sep());
            spans.push(Span::raw(format!("started {started}")));
        }
        spans.push(sep());
        spans.push(Span::raw(format_duration(summary.elapsed_secs)));
        if let Some(detail) = &self.detail {
            if !detail.model.is_empty() {
                spans.push(sep());
                spans.push(Span::raw(fit(&detail.model, 64)));
            }
            if let Some(parent) = &detail.forked_from_run_id {
                spans.push(sep());
                let short: String = parent.chars().take(12).collect();
                spans.push(Span::raw(format!("forked from {short}")));
            }
        }
        put_line(frame, area, 0, 0, spans);
        let mut line = Vec::new();
        if let Some(detail) = &self.detail {
            line.push(Span::raw(format!("{} steps", detail.steps.len())));
            for (glyph, color, count) in status_counts(&detail.steps) {
                line.push(Span::raw(" "));
                line.push(Span::styled(
                    format!("{glyph}{count}"),
                    Style::default().fg(color),
                ));
            }
            line.push(Span::raw("   "));
        }
        line.push(Span::styled(hints, dim));
        put_line(frame, area, 0, 1, line);
    }
}

/// First waiting run, else first running run, else the first (newest) run.
fn initial_run(runs: &[RunSummary]) -> Option<String> {
    ["waiting", "running"]
        .iter()
        .find_map(|status| runs.iter().find(|r| r.status == *status))
        .or_else(|| runs.first())
        .map(|r| r.id.clone())
}

/// First failed step, else waiting, else running, else the first step.
fn initial_node(steps: &[Node]) -> Option<String> {
    ["failed", "waiting", "running"]
        .iter()
        .find_map(|status| steps.iter().find(|n| n.status == *status))
        .or_else(|| steps.first())
        .map(|n| n.id.clone())
}

/// Non-zero per-status counts as `(glyph, color, count)`; statuses outside the
/// known set are counted together under `?`.
fn status_counts(steps: &[Node]) -> Vec<(&'static str, Color, usize)> {
    const ORDER: [&str; 8] = [
        "succeeded",
        "running",
        "waiting",
        "ready",
        "pending",
        "failed",
        "canceled",
        "interrupted",
    ];
    let mut out = Vec::new();
    let mut known = 0usize;
    for status in ORDER {
        let count = steps.iter().filter(|n| n.status == status).count();
        known += count;
        if count > 0 {
            out.push((status_glyph(status), status_color(status), count));
        }
    }
    let other = steps.len().saturating_sub(known);
    if other > 0 {
        out.push((status_glyph(""), status_color(""), other));
    }
    out
}
