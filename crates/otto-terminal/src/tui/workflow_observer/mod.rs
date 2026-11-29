//! Read-only workflow DAG presentation. The caller owns fetching and polling.
use std::collections::{HashMap, HashSet, VecDeque};

use crossterm::event::KeyCode;
use otto::workflow::observer::{Node, RunDetail, RunSummary, Snapshot};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

#[cfg(test)]
mod tests;

const ACCENT: Color = Color::Cyan;
const MAX_RUNS: usize = 256;
const MAX_NODES: usize = 512;
const NODE_WIDTH: usize = 25;
const COLUMN_WIDTH: usize = NODE_WIDTH + 7;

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
    Picker,
    Details,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
enum ReadState {
    #[default]
    Initial,
    Loading,
    Ready,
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
}

impl Page {
    pub(crate) fn apply(&mut self, snapshot: Snapshot) {
        self.read = ReadState::Ready;
        self.omitted_runs = snapshot.runs.len().saturating_sub(MAX_RUNS);
        self.runs = snapshot.runs.into_iter().take(MAX_RUNS).collect();
        if self.runs.is_empty() && snapshot.selected.is_none() {
            self.run = None;
            self.node = None;
            self.detail = None;
            self.omitted_nodes = 0;
            self.view = View::Graph;
        }
        if self.run.is_none() {
            self.run = snapshot
                .selected
                .as_ref()
                .map(|detail| detail.summary.id.clone())
                .or_else(|| self.runs.first().map(|run| run.id.clone()));
        }
        if let Some(mut detail) = snapshot.selected {
            if self.run.as_deref() == Some(detail.summary.id.as_str()) {
                self.omitted_nodes = detail.steps.len().saturating_sub(MAX_NODES);
                detail.steps.truncate(MAX_NODES);
                if self
                    .node
                    .as_ref()
                    .is_none_or(|id| !detail.steps.iter().any(|n| &n.id == id))
                {
                    self.node = detail.steps.first().map(|n| n.id.clone());
                    self.view = View::Graph;
                }
                self.detail = Some(detail);
            }
        }
        if self.run.is_some() && self.detail.is_none() {
            self.read = ReadState::Loading;
        }
        self.picker_index = self
            .runs
            .iter()
            .position(|r| Some(&r.id) == self.run.as_ref())
            .unwrap_or_else(|| self.picker_index.min(self.runs.len().saturating_sub(1)));
    }

    pub(crate) fn selected_run(&self) -> Option<String> {
        self.run.clone()
    }

    pub(crate) fn set_error(&mut self, message: String) {
        self.read = ReadState::Failed(message);
    }

    pub(crate) fn key(&mut self, key: KeyCode) -> Action {
        if self.view == View::Picker {
            return match key {
                KeyCode::Esc => {
                    self.view = View::Graph;
                    Action::None
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.picker_index = self.picker_index.saturating_sub(1);
                    Action::None
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.picker_index =
                        (self.picker_index + 1).min(self.runs.len().saturating_sub(1));
                    Action::None
                }
                KeyCode::Enter => {
                    self.view = View::Graph;
                    if let Some(run) = self.runs.get(self.picker_index) {
                        if self.run.as_deref() != Some(&run.id) {
                            self.run = Some(run.id.clone());
                            self.detail = None;
                            self.node = None;
                            self.omitted_nodes = 0;
                            self.read = ReadState::Loading;
                            return Action::Refresh;
                        }
                    }
                    Action::None
                }
                _ => Action::None,
            };
        }
        match key {
            KeyCode::Esc if self.view == View::Details => {
                self.view = View::Graph;
                Action::None
            }
            KeyCode::Esc => Action::Close,
            KeyCode::Char('r') => {
                self.view = View::Picker;
                Action::None
            }
            KeyCode::Enter if self.view == View::Graph => {
                if self.node.is_some() && self.detail.is_some() {
                    self.view = View::Details;
                }
                Action::None
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                if self.view == View::Graph =>
            {
                self.navigate(key);
                Action::None
            }
            _ => Action::None,
        }
    }

    fn navigate(&mut self, key: KeyCode) {
        let Some(detail) = self.detail.as_ref() else {
            return;
        };
        let graph = Graph::new(&detail.steps);
        let Some(current) = self
            .node
            .as_ref()
            .and_then(|id| graph.index.get(id).copied())
        else {
            return;
        };
        let choices: Vec<usize> = match key {
            KeyCode::Left => graph.parents[current].clone(),
            KeyCode::Right => graph.children[current].clone(),
            KeyCode::Up | KeyCode::Down => graph
                .levels
                .iter()
                .enumerate()
                .filter(|(i, level)| *i != current && **level == graph.levels[current])
                .map(|(i, _)| i)
                .collect(),
            _ => return,
        };
        let candidate = choices
            .into_iter()
            .filter(|&i| match key {
                KeyCode::Up => graph.rows[i] < graph.rows[current],
                KeyCode::Down => graph.rows[i] > graph.rows[current],
                _ => true,
            })
            .min_by_key(|&i| {
                (
                    graph.levels[i].abs_diff(graph.levels[current]),
                    graph.rows[i].abs_diff(graph.rows[current]),
                    i,
                )
            });
        if let Some(i) = candidate {
            self.node = Some(detail.steps[i].id.clone());
        }
    }

    pub(crate) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        frame.render_widget(Clear, area);
        let title = self
            .run
            .as_ref()
            .and_then(|id| self.runs.iter().find(|r| &r.id == id))
            .or_else(|| self.detail.as_ref().map(|d| &d.summary));
        let title = title
            .map(|r| {
                format!(
                    "{} · {} · {}",
                    safe(&r.workflow, 48),
                    safe(&r.id, 36),
                    safe(&r.status, 24)
                )
            })
            .unwrap_or_else(|| "Workflows".into());
        put(frame, area, 0, 0, &title, ACCENT, true);
        if area.height > 1 {
            put(
                frame,
                area,
                0,
                1,
                "←/→ dependencies   ↑/↓ peers   Enter details   r runs   Esc back",
                Color::DarkGray,
                false,
            );
        }
        let mut top = 2;
        match &self.read {
            ReadState::Failed(error) => {
                put(
                    frame,
                    area,
                    0,
                    top,
                    &format!("Error (showing last data): {}", safe(error, 160)),
                    Color::Red,
                    false,
                );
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
            ReadState::Ready => {}
        }
        if self.view == View::Picker {
            self.render_picker(frame, area, top);
        } else if let Some(detail) = &self.detail {
            if detail.steps.is_empty() {
                put(
                    frame,
                    area,
                    0,
                    top,
                    "No steps in this run.",
                    Color::DarkGray,
                    false,
                );
            } else if self.view == View::Details {
                self.render_details(frame, area, top, detail);
            } else {
                self.render_graph(frame, area, top, detail);
            }
        } else if matches!(self.read, ReadState::Ready | ReadState::Failed(_)) {
            put(
                frame,
                area,
                0,
                top,
                "No runs yet. Press r to browse runs.",
                Color::DarkGray,
                false,
            );
        }
        if area.height > 2 && (self.omitted_runs > 0 || self.omitted_nodes > 0) {
            let notice = format!(
                "Showing first {MAX_RUNS} runs / {MAX_NODES} nodes ({} runs, {} nodes omitted)",
                self.omitted_runs, self.omitted_nodes
            );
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

    fn render_picker(&self, frame: &mut Frame<'_>, area: Rect, top: u16) {
        put(
            frame,
            area,
            0,
            top,
            "Runs · Enter select · Esc cancel",
            ACCENT,
            false,
        );
        if self.runs.is_empty() {
            put(
                frame,
                area,
                0,
                top + 1,
                "No runs available.",
                Color::DarkGray,
                false,
            );
            return;
        }
        let available = area.height.saturating_sub(top + 2) as usize;
        let start = self
            .picker_index
            .saturating_sub(available.saturating_sub(1));
        for (row, run) in self.runs.iter().skip(start).take(available).enumerate() {
            let selected = start + row == self.picker_index;
            let text = format!(
                "{} {} · {} · {}",
                if selected { "›" } else { " " },
                safe(&run.workflow, 42),
                safe(&run.id, 32),
                safe(&run.status, 20)
            );
            put(
                frame,
                area,
                0,
                top + 1 + row as u16,
                &text,
                if selected { ACCENT } else { Color::White },
                selected,
            );
        }
    }

    fn render_details(&self, frame: &mut Frame<'_>, area: Rect, top: u16, detail: &RunDetail) {
        let Some(node) = self
            .node
            .as_ref()
            .and_then(|id| detail.steps.iter().find(|n| &n.id == id))
        else {
            return;
        };
        let downstream: Vec<_> = detail
            .steps
            .iter()
            .filter(|n| n.needs.contains(&node.id))
            .map(|n| n.id.as_str())
            .collect();
        let fields = [
            format!("Step: {}", safe(&node.id, 120)),
            format!("Agent: {}", safe(&node.agent, 120)),
            format!(
                "Status: {} · attempt {}",
                safe(&node.status, 80),
                node.attempt
            ),
            format!(
                "Needs: {}",
                bounded_list(node.needs.iter().map(String::as_str), 250)
            ),
            format!(
                "Downstream: {}",
                bounded_list(downstream.iter().copied(), 250)
            ),
            format!(
                "Duration: {}",
                node.elapsed_secs
                    .map(|s| format!("{s}s"))
                    .unwrap_or_else(|| "—".into())
            ),
            format!("Error: {}", safe(&node.error, 250)),
            "Esc returns to DAG".into(),
        ];
        for (i, text) in fields.iter().enumerate() {
            put(
                frame,
                area,
                0,
                top.saturating_add(i as u16),
                text,
                if i == 0 { ACCENT } else { Color::White },
                i == 0,
            );
        }
    }

    fn render_graph(&self, frame: &mut Frame<'_>, area: Rect, top: u16, detail: &RunDetail) {
        let graph = Graph::new(&detail.steps);
        let Some(selected) = self
            .node
            .as_ref()
            .and_then(|id| graph.index.get(id).copied())
        else {
            return;
        };
        // Bound the edge canvas independently of terminal dimensions.
        let height = (area.height.saturating_sub(top + 1) as usize).min(80);
        let width = (area.width as usize).min(240);
        if height == 0 || width == 0 {
            return;
        }
        let x_scroll = (graph.levels[selected] * COLUMN_WIDTH)
            .saturating_sub(width.saturating_sub(NODE_WIDTH) / 2);
        let y_scroll = graph.rows[selected].saturating_sub(height / 2);
        // Edge masks are drawn before labels. Skipped-level edges route in the
        // destination column's gutter, leaving intermediate labels intact.
        let mut mask = vec![0u8; width.saturating_mul(height)];
        let mut edge = |x: usize, y: usize, bit: u8| {
            if let (Some(col), Some(row)) = (x.checked_sub(x_scroll), y.checked_sub(y_scroll)) {
                if col < width && row < height {
                    mask[row * width + col] |= bit;
                }
            }
        };
        for (dst, parents) in graph.parents.iter().enumerate() {
            let dx = graph.levels[dst] * COLUMN_WIDTH;
            let dy = graph.rows[dst];
            for &src in parents {
                let sx = graph.levels[src] * COLUMN_WIDTH + NODE_WIDTH;
                let sy = graph.rows[src];
                if sx >= dx {
                    continue;
                }
                let bend = dx - 3;
                for x in sx..=bend {
                    edge(x, sy, 1);
                }
                for y in sy.min(dy)..=sy.max(dy) {
                    edge(bend, y, 2);
                }
                for x in bend..dx {
                    edge(x, dy, 1);
                }
            }
        }
        for row in 0..height {
            for col in 0..width {
                let glyph = match mask[row * width + col] {
                    1 => "─",
                    2 => "│",
                    3 => "┼",
                    _ => continue,
                };
                put(
                    frame,
                    area,
                    col as u16,
                    top + row as u16,
                    glyph,
                    Color::DarkGray,
                    false,
                );
            }
        }
        for (i, node) in detail.steps.iter().enumerate() {
            let x = graph.levels[i] * COLUMN_WIDTH;
            let y = graph.rows[i];
            if let (Some(x), Some(y)) = (x.checked_sub(x_scroll), y.checked_sub(y_scroll)) {
                if x < width && y < height {
                    let label = format!(
                        "{} {}",
                        status_glyph(&node.status),
                        safe(&node.id, NODE_WIDTH - 3)
                    );
                    put(
                        frame,
                        area,
                        x as u16,
                        top + y as u16,
                        &label,
                        if i == selected { ACCENT } else { Color::White },
                        i == selected,
                    );
                    put(
                        frame,
                        area,
                        x as u16 + 2,
                        top + y as u16 + 1,
                        &format!("{} · {}", safe(&node.agent, 11), safe(&node.status, 10)),
                        Color::DarkGray,
                        false,
                    );
                }
            }
        }
        if self.omitted_nodes > 0 {
            put(
                frame,
                area,
                0,
                area.height - 1,
                "Graph truncated; additional nodes not shown",
                Color::DarkGray,
                false,
            );
        }
    }
}

// Project the recorded StepStatus; dependencies never advance a node's status.
fn status_glyph(status: &str) -> &'static str {
    match status {
        "pending" => "○",
        "ready" => "◌",
        "running" => "▶",
        "waiting" => "◇",
        "succeeded" => "✓",
        "failed" => "✕",
        "canceled" => "⊘",
        "interrupted" => "!",
        _ => "?",
    }
}

fn bounded_list<'a>(items: impl IntoIterator<Item = &'a str>, limit: usize) -> String {
    let mut out = String::new();
    for item in items {
        let remaining = limit.saturating_sub(out.chars().count());
        if remaining < 3 {
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(&safe(item, remaining.saturating_sub(2)));
    }
    out
}

fn safe(value: &str, limit: usize) -> String {
    let mut output = String::new();
    for ch in value.chars().take(limit) {
        output.push(if ch.is_control() || ch == '\u{1b}' {
            ' '
        } else {
            ch
        });
    }
    if value.chars().nth(limit).is_some() {
        output.push('…');
    }
    output
}

fn put(frame: &mut Frame<'_>, area: Rect, x: u16, y: u16, text: &str, color: Color, bold: bool) {
    if x >= area.width || y >= area.height {
        return;
    }
    let rect = Rect::new(
        area.x.saturating_add(x),
        area.y.saturating_add(y),
        area.width - x,
        1,
    );
    let mut style = Style::default().fg(color);
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(text.to_owned(), style))),
        rect,
    );
}

struct Graph {
    index: HashMap<String, usize>,
    parents: Vec<Vec<usize>>,
    children: Vec<Vec<usize>>,
    levels: Vec<usize>,
    rows: Vec<usize>,
}

impl Graph {
    fn new(nodes: &[Node]) -> Self {
        let mut index = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            index.entry(node.id.clone()).or_insert(i);
        }
        let mut parents = vec![Vec::new(); nodes.len()];
        let mut children = vec![Vec::new(); nodes.len()];
        for (i, node) in nodes.iter().enumerate() {
            let mut seen = HashSet::new();
            for need in &node.needs {
                if let Some(&p) = index.get(need) {
                    if p != i && seen.insert(p) {
                        parents[i].push(p);
                        children[p].push(i);
                    }
                }
            }
        }
        // Topological longest-path ranks support edges that skip a rank.
        // Cycles cannot be laid out as a DAG; bound traversal and place their
        // unresolved nodes in the first column instead of looping forever.
        let mut indegree: Vec<_> = parents.iter().map(Vec::len).collect();
        let mut queue: VecDeque<_> = indegree
            .iter()
            .enumerate()
            .filter(|(_, d)| **d == 0)
            .map(|(i, _)| i)
            .collect();
        let mut levels = vec![0usize; nodes.len()];
        while let Some(i) = queue.pop_front() {
            for &child in &children[i] {
                levels[child] = levels[child].max(levels[i] + 1);
                indegree[child] -= 1;
                if indegree[child] == 0 {
                    queue.push_back(child);
                }
            }
        }
        let mut counts = vec![0usize; nodes.len().saturating_add(1)];
        let rows = levels
            .iter()
            .map(|&level| {
                let row = counts[level] * 3;
                counts[level] += 1;
                row
            })
            .collect();
        Self {
            index,
            parents,
            children,
            levels,
            rows,
        }
    }
}
