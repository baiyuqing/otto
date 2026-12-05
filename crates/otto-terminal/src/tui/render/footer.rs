//! Draws the one-row session status and contextual observer discovery.
use otto::app::Info;
use otto_core::model::Usage;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Paragraph, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::tui::app::{App, workflow::Activity};
use crate::tui::layout::{
    escape_single_line_text, footer_workspace, format_cache_hit_rate, format_context_percentage,
    format_token_count,
};
use otto::subagent::tasks::TaskStatus;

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
        if !matches!(&app.screen, crate::tui::app::Screen::Observer)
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

    /// The essential fields occupy the first columns; optional status only uses spare room.
    pub(super) fn text(&self, width: u16) -> String {
        let model = escape_single_line_text(&self.info.model);
        let model = if model.is_empty() { "unknown" } else { &model };
        let workspace = escape_single_line_text(&footer_workspace(&self.info.workspace));
        let workspace = if workspace.is_empty() {
            "?"
        } else {
            &workspace
        };
        let context = if self.info.context_input_tokens_pending {
            "ctx ?%".to_string()
        } else if self.info.context_input_tokens_present && self.info.context_window > 0 {
            format!(
                "ctx {}",
                format_context_percentage(self.info.context_input_tokens, self.info.context_window)
            )
        } else {
            "ctx —".to_string()
        };
        let warnings = &self.warnings;
        let mut text = format!("project {workspace} | {model} | {context}");
        if !warnings.is_empty() {
            // Keep the most urgent warning before the identity, but let the model and
            // context remain visible even when a diagnostic is verbose.
            let warning = warnings.join(" · ");
            let essential_width = UnicodeWidthStr::width(text.as_str());
            let allowance = usize::from(width).saturating_sub(essential_width + 3);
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
                text = format!("{short} | {text}");
            }
        }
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
        let mode =
            if self.info.approval_settings.policy == otto_core::approval::ApprovalPolicy::Never {
                "NEVER"
            } else {
                self.info.approval_mode.label()
            };
        let extras = [
            format!(" | {mode}"),
            format!(
                " | {}",
                escape_single_line_text(self.info.sandbox.status_summary())
            ),
            format!(" | {total}"),
            usage,
            format!(
                " | thinking {}",
                if self.info.thinking.is_empty() {
                    "default".into()
                } else {
                    escape_single_line_text(&self.info.thinking)
                }
            ),
            format!(
                " | /session · {}",
                escape_single_line_text(&self.info.session_id)
            ),
        ];
        for extra in extras {
            // Do not show partial fields when the footer has little room.
            if UnicodeWidthStr::width(text.as_str()) + UnicodeWidthStr::width(extra.as_str())
                > usize::from(width)
            {
                break;
            }
            text.push_str(&extra);
        }
        text
    }
}

impl Widget for Footer<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Paragraph::new(self.text(area.width))
            .style(Style::default().add_modifier(Modifier::DIM))
            .render(area, buf);
    }
}

#[cfg(test)]
pub(crate) fn footer_text(app: &App) -> String {
    Footer::new(app).text(u16::MAX)
}
