//! DAG layout, graph rendering and keyboard navigation of the workflow page.
use std::collections::{HashMap, HashSet, VecDeque};

use crossterm::event::KeyCode;
use otto_runtime::workflow::observer::{Node, RunDetail};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};

use super::{
    Page,
    text::{fit, format_duration, put_style, status_color, status_glyph},
};

pub(super) const NODE_WIDTH: usize = 25;
pub(super) const COLUMN_WIDTH: usize = NODE_WIDTH + 7;
/// Upper bounds of the edge canvas, independent of the terminal size.
const MAX_CANVAS_HEIGHT: usize = 80;
const MAX_CANVAS_WIDTH: usize = 240;

impl Page {
    pub(super) fn navigate(&mut self, key: KeyCode) {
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
            let id = detail.steps[i].id.clone();
            self.select_node(Some(id));
        }
    }

    /// Draws the graph into `area`; the selected node is kept near the center.
    pub(super) fn render_graph(&self, frame: &mut Frame<'_>, area: Rect, detail: &RunDetail) {
        let graph = Graph::new(&detail.steps);
        let Some(selected) = self
            .node
            .as_ref()
            .and_then(|id| graph.index.get(id).copied())
        else {
            return;
        };
        let height = (area.height as usize).min(MAX_CANVAS_HEIGHT);
        let width = (area.width as usize).min(MAX_CANVAS_WIDTH);
        if height == 0 || width == 0 {
            return;
        }
        // Scroll only when the selected node (label and caption rows) would
        // not be fully visible from the origin; then center it.
        let node_x = graph.levels[selected] * COLUMN_WIDTH;
        let x_scroll = if node_x + NODE_WIDTH <= width {
            0
        } else {
            node_x.saturating_sub(width.saturating_sub(NODE_WIDTH) / 2)
        };
        let node_y = graph.rows[selected];
        let y_scroll = if node_y + 2 <= height {
            0
        } else {
            node_y.saturating_sub(height / 2)
        };
        // Edge masks are drawn before labels. Skipped-level edges route in the
        // destination column's gutter, leaving intermediate labels intact.
        let mut mask = vec![0u8; width.saturating_mul(height)];
        let mut edge = |x: usize, y: usize, bit: u8| {
            if let (Some(col), Some(row)) = (x.checked_sub(x_scroll), y.checked_sub(y_scroll))
                && col < width
                && row < height
            {
                mask[row * width + col] |= bit;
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
        let edge_style = Style::default().fg(Color::DarkGray);
        for row in 0..height {
            for col in 0..width {
                let glyph = match mask[row * width + col] {
                    1 => "─",
                    2 => "│",
                    3 => "┼",
                    _ => continue,
                };
                put_style(frame, area, col as u16, row as u16, glyph, edge_style);
            }
        }
        for (i, node) in detail.steps.iter().enumerate() {
            let x = graph.levels[i] * COLUMN_WIDTH;
            let y = graph.rows[i];
            let (Some(x), Some(y)) = (x.checked_sub(x_scroll), y.checked_sub(y_scroll)) else {
                continue;
            };
            if x >= width || y >= height {
                continue;
            }
            let label = format!(
                "{} {}",
                status_glyph(&node.status),
                fit(&node.id, NODE_WIDTH - 2)
            );
            let mut style = Style::default().fg(status_color(&node.status));
            if i == selected {
                style = style.add_modifier(Modifier::REVERSED | Modifier::BOLD);
            }
            put_style(frame, area, x as u16, y as u16, &label, style);
            put_style(
                frame,
                area,
                (x + 2) as u16,
                (y + 1) as u16,
                &node_caption(node),
                Style::default().fg(Color::DarkGray),
            );
        }
    }
}

/// Second line of a node, at most `NODE_WIDTH - 2` columns.
pub(super) fn node_caption(node: &Node) -> String {
    let limit = NODE_WIDTH - 2;
    let elapsed = node.elapsed_secs.map(format_duration);
    if node.kind == "approval" {
        let candidates = match (node.status == "waiting", elapsed) {
            // The compact form keeps `4m50s` and `1h02m` within the node width.
            (true, Some(elapsed)) => vec![
                format!("approval · waiting {elapsed}"),
                format!("approval waiting {elapsed}"),
            ],
            (false, Some(elapsed)) => vec![format!("approval · {elapsed}")],
            (_, None) => vec!["approval".to_owned()],
        };
        let chosen = candidates
            .iter()
            .find(|text| text.chars().count() <= limit)
            .unwrap_or(&candidates[0]);
        return fit(chosen, limit);
    }
    let mut rest: Vec<String> = Vec::new();
    if let Some(elapsed) = elapsed {
        rest.push(elapsed);
    }
    if node.attempt > 1 {
        rest.push(format!("×{}", node.attempt));
    }
    if node.reused {
        rest.push("reused".to_owned());
    }
    let rest = rest.join(" ");
    if rest.is_empty() {
        return fit(&node.agent, limit);
    }
    // The agent name is shortened first so the rest stays complete.
    let budget = limit.saturating_sub(rest.chars().count() + 1);
    let agent = fit(&node.agent, budget);
    if agent.is_empty() {
        fit(&rest, limit)
    } else {
        format!("{agent} {rest}")
    }
}

pub(super) struct Graph {
    pub(super) index: HashMap<String, usize>,
    pub(super) parents: Vec<Vec<usize>>,
    pub(super) children: Vec<Vec<usize>>,
    pub(super) levels: Vec<usize>,
    pub(super) rows: Vec<usize>,
}

impl Graph {
    pub(super) fn new(nodes: &[Node]) -> Self {
        let mut index = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            index.entry(node.id.clone()).or_insert(i);
        }
        let mut parents = vec![Vec::new(); nodes.len()];
        let mut children = vec![Vec::new(); nodes.len()];
        for (i, node) in nodes.iter().enumerate() {
            let mut seen = HashSet::new();
            for need in &node.needs {
                if let Some(&p) = index.get(need)
                    && p != i
                    && seen.insert(p)
                {
                    parents[i].push(p);
                    children[p].push(i);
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
