//! Draws up to two rows of session status, cumulative usage and discovery.
use otto_runtime::app::Info;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Color::Rgb, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::terminal::tui::app::{App, workflow::Activity};
use crate::terminal::tui::layout::{escape_single_line_text, footer_workspace};
use otto_runtime::sandbox::info::SandboxMode;
use otto_runtime::subagent::tasks::TaskStatus;

mod context_bar;
mod usage;

/// The status row: workspace, model, context use, warnings and session settings.
pub(super) struct Footer<'a> {
    info: &'a Info,
    app: &'a App,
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
            app,
            warnings,
        }
    }

    pub(super) fn height(&self, width: u16) -> u16 {
        self.rows(width).len() as u16
    }

    fn rows(&self, width: u16) -> Vec<Vec<Segment>> {
        let mut status = self.status_segments(width, false);
        let mut usage = usage::segments(self.app, width);
        if row_width(&status) + 3 + row_width(&usage) <= usize::from(width) {
            status.extend(field("", dim()));
            status.append(&mut usage);
            self.append_extras(&mut status, width);
            if let Some(breakdown) = usage::breakdown(self.app) {
                let extra = field(&breakdown, dim());
                if row_width(&status) + row_width(&extra) <= usize::from(width) {
                    status.extend(extra);
                }
            }
            vec![status]
        } else {
            let status = self.status_segments(width, true);
            if let Some(breakdown) = usage::breakdown(self.app) {
                let extra = field(&breakdown, dim());
                if row_width(&usage) + row_width(&extra) <= usize::from(width) {
                    usage.extend(extra);
                }
            }
            vec![status, usage]
        }
    }

    /// Identity and context, followed by optional settings. Warnings take
    /// priority over identity when the terminal cannot accommodate both.
    fn status_segments(&self, width: u16, extras: bool) -> Vec<Segment> {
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
        let context = context_bar::segments(self.info, false);
        if row_width(&row) + row_width(&context) > usize::from(width) {
            // Context takes priority over identity on very small terminals.
            row = context;
            let model = pill(model, Rgb(46, 16, 101), Rgb(221, 214, 254));
            if row_width(&row) + row_width(&model) < usize::from(width) {
                row.push(Segment::plain(" "));
                row.extend(model);
            }
        } else {
            let with_bar = context_bar::segments(self.info, true);
            if self.warnings.is_empty()
                && row_width(&row) + row_width(&with_bar) <= usize::from(width)
            {
                row.extend(with_bar);
            } else {
                row.extend(context);
            }
        }
        if !self.warnings.is_empty() {
            // Keep the most urgent warning before the identity, but let the model and
            // context remain visible even when a diagnostic is verbose. The pill adds
            // 2 columns of padding and 1 separating space.
            let warning = self.warnings.join(" · ");
            if row_width(&row) + 3 + 8 > usize::from(width) {
                row = context_bar::segments(self.info, false);
            }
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
        if extras {
            self.append_extras(&mut row, width);
        }
        row
    }

    fn append_extras(&self, row: &mut Vec<Segment>, width: u16) {
        for extra in self.extras() {
            // Do not show partial fields when the footer has little room.
            if row_width(row) + row_width(&extra) > usize::from(width) {
                break;
            }
            row.extend(extra);
        }
    }

    /// The optional fields in priority order; each is shown whole or not at all.
    fn extras(&self) -> Vec<Vec<Segment>> {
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
        let lines: Vec<Line> = self
            .rows(area.width)
            .into_iter()
            .map(|row| {
                Line::from(
                    row.into_iter()
                        .map(|segment| Span::styled(segment.text, segment.style))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        Paragraph::new(lines).render(area, buf);
    }
}

#[cfg(test)]
pub(crate) fn footer_text(app: &App) -> String {
    Footer::new(app)
        .rows(u16::MAX)
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|segment| segment.text)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
