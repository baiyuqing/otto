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
                format!(" {name} ~{tokens} "),
                Style::default().fg(color),
            ));
        }
        let estimate = format!(
            "Section estimates ~{total} tokens · selected request basis · not provider usage"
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
    draw_surface(frame, right, &preview, &preview_state);
    geometry.document = Some(right);
    geometry
}
