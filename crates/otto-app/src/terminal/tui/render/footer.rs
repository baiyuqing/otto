//! Draws the one-row session status and contextual observer discovery.
use otto_core::model::Usage;
use otto_runtime::app::Info;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Color::Rgb, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::terminal::tui::app::{App, workflow::Activity};
use crate::terminal::tui::layout::{
    escape_single_line_text, footer_workspace, format_cache_hit_rate, format_token_count,
};
use otto_runtime::sandbox::info::SandboxMode;
use otto_runtime::subagent::tasks::TaskStatus;

mod context_bar;

/// The status row: workspace, model, context use, warnings and token totals.
pub(super) struct Footer<'a> {
    info: &'a Info,
    usage: &'a Usage,
    cache_breakdown_complete: Option<bool>,
    /// Status message, observer hint and workflow activity, in display order.
    warnings: Vec<String>,
}

impl<'a> Footer<'a> {
    pub(super) fn new(app: &'a App) -> Self {
        let mut warnings = Vec::new();
        if let Some(status) = &app.status {
            warnings.push(escape_single_line_text(status));
        }
        if !matches!(&app.screen, crate::terminal::tui::app::Screen::Observer)
            && app
                .tasks
                .iter()
                .any(|task| matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
        {
            warnings.push(format!(
                "Press {} to view sub-agent observer",
                app.observer.bindings.entry_label
            ));
        }
        if app.connected {
            let suffix = if app.observer.bindings.workflow_available() {
                " · F7 to view"
            } else {
                ""
            };
            match app.workflow.activity {
                Activity::Known { waiting, .. } if waiting > 0 => {
                    warnings.push(format!("workflow waiting{suffix}"))
                }
                Activity::Known { running, .. } if running > 0 => {
                    warnings.push(format!("workflow running{suffix}"))
                }
                _ => {}
            }
        }
        Self {
            info: &app.info,
            usage: &app.usage,
            cache_breakdown_complete: app.cache_breakdown_complete,
            warnings,
        }
    }

    /// The row as ordered segments. The essential fields occupy the first
    /// columns; optional fields are appended whole while they fit `width`.
    pub(super) fn segments(&self, width: u16) -> Vec<Segment> {
        let model = escape_single_line_text(&self.info.model);
        let model = if model.is_empty() { "unknown" } else { &model };
        let workspace = escape_single_line_text(&footer_workspace(&self.info.workspace));
        let workspace = if workspace.is_empty() {
            "?"
        } else {
            &workspace
        };
        let mut row = Vec::new();
        row.extend(pill(workspace, Rgb(19, 78, 74), Rgb(153, 246, 228)));
        row.push(Segment::plain(" "));
        row.extend(pill(model, Rgb(46, 16, 101), Rgb(221, 214, 254)));
        row.push(Segment::plain(" "));
        row.extend(context_bar::segments(self.info));
        if !self.warnings.is_empty() {
            // Keep the most urgent warning before the identity, but let the model and
            // context remain visible even when a diagnostic is verbose. The pill adds
            // 2 columns of padding and 1 separating space.
            let warning = self.warnings.join(" · ");
            let allowance = usize::from(width).saturating_sub(row_width(&row) + 3);
            let mut short = String::new();
            for ch in warning.chars() {
                if UnicodeWidthStr::width(short.as_str()) + UnicodeWidthChar::width(ch).unwrap_or(0)
                    > allowance
                {
                    break;
                }
                short.push(ch);
            }
            if !short.is_empty() {
                let mut with_warning = pill(&short, Rgb(120, 53, 15), Rgb(253, 230, 138));
                with_warning.push(Segment::plain(" "));
                with_warning.append(&mut row);
                row = with_warning;
            }
        }
        for extra in self.extras() {
            // Do not show partial fields when the footer has little room.
            if row_width(&row) + row_width(&extra) > usize::from(width) {
                break;
            }
            row.extend(extra);
        }
        row
    }

    /// The optional fields in priority order; each is shown whole or not at all.
    fn extras(&self) -> Vec<Vec<Segment>> {
        let recorded = self.info.recorded_usage;
        let (label, input, output, cached) = match recorded {
            Some(r) => (
                "recorded",
                r.total.input,
                r.total.output,
                r.cached_input_tokens,
            ),
            None => (
                "tokens",
                self.usage.input_tokens,
                self.usage.output_tokens,
                (self.cache_breakdown_complete == Some(true) && self.usage.input_tokens > 0)
                    .then_some(self.usage.cached_input_tokens),
            ),
        };
        let total = format!(
            "{label} {}/{}",
            format_token_count(input),
            format_token_count(output)
        );
        let mut usage = String::new();
        if let Some(r) = recorded {
            for (scope, pair) in [("main", r.main), ("sub", r.children), ("other", r.other)] {
                if scope != "other" || pair != Default::default() {
                    usage.push_str(&format!(
                        " {scope} {}/{}",
                        format_token_count(pair.input),
                        format_token_count(pair.output)
                    ));
                }
            }
        }
        if let Some(cached) = cached {
            usage.push_str(&format!(" (cached {}", format_token_count(cached)));
            if let Some(rate) = format_cache_hit_rate(cached, input) {
                usage.push_str(&format!(", {rate}"));
            }
            usage.push(')');
        }
        let never =
            self.info.approval_settings.policy == otto_core::approval::ApprovalPolicy::Never;
        let mode = if never {
            "NEVER"
        } else {
            self.info.approval_mode.label()
        };
        let mode_style =
            if never || self.info.approval_mode == otto_core::approval::ApprovalMode::Yolo {
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else {
                dim()
            };
        let sandbox_style = match self.info.sandbox.mode {
            SandboxMode::Off | SandboxMode::Unavailable => Style::default().fg(Color::Red),
            SandboxMode::Seatbelt => dim(),
        };
        let thinking = if self.info.thinking.is_empty() {
            "default".into()
        } else {
            escape_single_line_text(&self.info.thinking)
        };
        vec![
            field(mode, mode_style),
            field(
                &escape_single_line_text(self.info.sandbox.status_summary()),
                sandbox_style,
            ),
            field(&total, dim()),
            vec![Segment::new(usage, dim())],
            field(&format!("thinking {thinking}"), dim()),
            field(
                &format!(
                    "/session · {}",
                    escape_single_line_text(&self.info.session_id)
                ),
                dim(),
            ),
        ]
    }
}

/// One styled run of the row.
pub(super) struct Segment {
    text: String,
    style: Style,
}

impl Segment {
    fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }

    fn plain(text: &str) -> Self {
        Self::new(text, Style::default())
    }

    fn width(&self) -> usize {
        UnicodeWidthStr::width(self.text.as_str())
    }
}

fn row_width(segments: &[Segment]) -> usize {
    segments.iter().map(Segment::width).sum()
}

pub(super) fn dim() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}

/// ` text ` with one column of padding on each side.
fn pill(text: &str, bg: Color, fg: Color) -> Vec<Segment> {
    vec![Segment::new(
        format!(" {text} "),
        Style::default().bg(bg).fg(fg),
    )]
}

/// A dim ` | ` separator followed by the field text in `style`.
fn field(text: &str, style: Style) -> Vec<Segment> {
    vec![Segment::new(" | ", dim()), Segment::new(text, style)]
}

impl Widget for Footer<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let spans: Vec<Span> = self
            .segments(area.width)
            .into_iter()
            .map(|segment| Span::styled(segment.text, segment.style))
            .collect();
        Paragraph::new(Line::from(spans)).render(area, buf);
    }
}

#[cfg(test)]
pub(crate) fn footer_text(app: &App) -> String {
    Footer::new(app)
        .segments(u16::MAX)
        .into_iter()
        .map(|segment| segment.text)
        .collect()
}
