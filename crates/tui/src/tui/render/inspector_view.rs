//! Session Inspector framing; normal Chat and shared surfaces stay unchanged.
use crate::tui::{
    interaction::{State, View},
    widgets::{Geometry, draw_surface},
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Tabs},
};

const COLORS: [Color; 6] = [
    Color::Cyan,
    Color::Yellow,
    Color::Magenta,
    Color::Green,
    Color::Blue,
    Color::LightRed,
];

pub(super) fn draw(frame: &mut Frame, area: Rect, view: &View, state: &State) -> Geometry {
    let Some(header) = &view.inspector else {
        return draw_surface(frame, area, view, state);
    };
    let parts = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(if header.timeline { 0 } else { 3 }),
        Constraint::Min(1),
    ])
    .split(area);
    frame.render_widget(
        Tabs::new(["Context", "Timeline"])
            .select(usize::from(header.timeline))
            .style(Style::default().fg(Color::DarkGray))
            .highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
            .divider(" │ ")
            .block(
                Block::default()
                    .borders(Borders::BOTTOM)
                    .border_style(Style::default().fg(Color::Cyan))
                    .title(" Session Inspector · read-only · F5/Esc close · Tab/Shift+Tab switch "),
            ),
        parts[0],
    );
    if !header.timeline {
        let total: i64 = header.segments.iter().map(|(_, value)| *value).sum();
        let mut bar = Vec::new();
        let mut legend = Vec::new();
        let mut used = 0;
        let mut cumulative = 0;
        for (index, (name, tokens)) in header.segments.iter().enumerate() {
            cumulative += tokens;
            let end = if total > 0 {
                ((cumulative as f64 / total as f64) * f64::from(area.width)) as usize
            } else {
                0
            };
            let color = COLORS[index % COLORS.len()];
            bar.push(Span::styled(
                "━".repeat(end.saturating_sub(used)),
                Style::default().fg(color),
            ));
            used = end;
            legend.push(Span::styled(
                format!(
                    " {name} ~{} ",
                    crate::tui::layout::format_token_count(*tokens)
                ),
                Style::default().fg(color),
            ));
        }
        let partial = view.rows.iter().any(|row| {
            row.id == "cost:0"
                && row
                    .cells
                    .first()
                    .is_some_and(|label| label.contains("partial"))
        });
        let estimate = format!(
            "Section sum{} ~{} tokens · not provider usage",
            if partial {
                " (partial; opaque prefix)"
            } else {
                ""
            },
            crate::tui::layout::format_token_count(total),
        );
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(bar),
                Line::from(legend),
                Line::from(estimate),
            ]),
            parts[1],
        );
    }
    let body = parts[2];
    let mut list = view.clone();
    if body.width < 100 {
        // Enter opens the complete document; no squeezed inline preview.
        for row in &mut list.rows {
            row.detail.clear();
        }
        return draw_surface(frame, body, &list, state);
    }
    let split = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(body);
    let selected = state
        .selected_row
        .as_ref()
        .and_then(|id| view.rows.iter().find(|row| &row.id == id));
    let text = selected
        .map(|row| row.detail.as_str())
        .filter(|text| !text.is_empty())
        .unwrap_or(
            "Select an item to preview. Enter opens full details; sections expand in place.",
        );
    for row in &mut list.rows {
        row.detail.clear();
    }
    let mut geometry = draw_surface(frame, split[0], &list, state);
    let preview = View {
        title: "Detail preview · Enter to scroll".into(),
        document: text.into(),
        ..View::default()
    };
    let preview_state = State::new(&preview);
    frame.render_widget(
        Block::default()
            .borders(Borders::LEFT)
            .border_style(Style::default().fg(Color::Cyan)),
        split[1],
    );
    let right = Rect {
        x: split[1].x.saturating_add(1),
        width: split[1].width.saturating_sub(1),
        ..split[1]
    };
    let preview_geometry = draw_surface(frame, right, &preview, &preview_state);
    geometry.document = Some(right);
    geometry.document_text = preview_geometry.document_text;
    geometry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::{
        backend::Reply,
        features::{Inspector, Presenter},
    };
    use otto_agent::context_report::{
        ContextItem, ContextReport, ContextSection, PromptPartKind, SectionKind,
    };
    use ratatui::{Terminal, backend::TestBackend};

    fn item(label: &str, tokens: i64) -> ContextItem {
        ContextItem {
            label: label.into(),
            tokens,
            text: "synthetic".into(),
            position: None,
            prompt_kind: None,
        }
    }

    fn attributed(label: &str, tokens: i64, kind: PromptPartKind) -> ContextItem {
        ContextItem {
            prompt_kind: Some(kind),
            ..item(label, tokens)
        }
    }

    fn view(partial: bool) -> View {
        let mut inspector = Inspector::new(&[]);
        inspector.receive(Reply::Context(ContextReport {
            model: "synthetic".into(),
            context_window: 0,
            compaction_threshold: 0,
            estimated_total: 1200,
            estimate_complete: !partial,
            reported_input_tokens: None,
            sections: vec![
                ContextSection {
                    kind: SectionKind::SystemPrompt,
                    tokens: 700,
                    items: vec![
                        attributed("Core instructions", 300, PromptPartKind::CoreInstructions),
                        attributed(
                            "Workspace instructions",
                            200,
                            PromptPartKind::WorkspaceInstructions,
                        ),
                        attributed("Capability context", 150, PromptPartKind::CapabilityContext),
                        item("opaque", 50),
                    ],
                },
                ContextSection {
                    kind: SectionKind::Tools,
                    tokens: 1500,
                    items: vec![item("private tool 1", 500), item("private tool 4", 200)],
                },
                ContextSection {
                    kind: SectionKind::McpTools,
                    tokens: 800,
                    items: vec![
                        item("private tool 2", 400),
                        item("private tool 3", 300),
                        item("private tool 5", 100),
                    ],
                },
            ],
            last_sent: None,
            not_in_request: None,
        }));
        inspector.view()
    }

    fn screen(width: u16, selected: usize, inspector: bool, partial: bool) -> String {
        let mut view = view(partial);
        if !inspector {
            view.inspector = None;
        }
        let mut state = State::new(&view);
        state.selected_row = Some(format!("cost:{selected}"));
        state.scroll = selected as u16;
        let mut terminal = Terminal::new(TestBackend::new(width, 22)).unwrap();
        terminal
            .draw(|frame| {
                draw(frame, frame.area(), &view, &state);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn cost_rows_render_at_88_and_in_55_percent_inspector_with_scrolling() {
        for (width, inspector) in [(88, false), (88, true), (120, true)] {
            let first = screen(width, 0, inspector, true);
            assert!(
                first.contains("Core instructions  ~300 tokens"),
                "width {width}: {first}"
            );
            assert!(
                first.contains("Section sum (partial; opaque prefix)  ~3k tokens"),
                "width {width}: {first}"
            );
            for expected in [
                "Workspace instructions  ~200 tokens",
                "Capability context  ~150 tokens",
                "Other prompt  ~50 tokens",
            ] {
                assert!(first.contains(expected), "width {width}: {first}");
            }
            let complete = screen(width, 0, inspector, false);
            assert!(
                complete.contains("Section sum (not usage)  ~3k tokens"),
                "width {width}: {complete}"
            );
            let ranked = screen(width, 7, inspector, true);
            for expected in [
                "Tool schema #1 (built-in)  ~500 tokens",
                "Tool schema #2 (MCP)  ~400 tokens",
                "Tool schema #3 (MCP)  ~300 tokens",
            ] {
                assert!(ranked.contains(expected), "width {width}: {ranked}");
            }
            let last = screen(width, 9, inspector, true);
            assert!(
                last.contains("Tool schema #5 (MCP)  ~100 tokens"),
                "width {width}: {last}"
            );
            assert!(
                last.contains("Tool schema #4 (built-in)  ~200 tokens"),
                "width {width}: {last}"
            );
            assert!(
                !last.contains("private tool 1"),
                "tool name leaked at {width}"
            );
        }
    }
}

#[cfg(test)]
mod layout_tests;
