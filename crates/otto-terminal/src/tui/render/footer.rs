//! One-row session status and contextual observer discovery.
use super::*;
use crate::tui::app::workflow::Activity;
use crate::tui::layout::{footer_workspace, format_context_percentage};

pub(super) fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    frame.render_widget(
        Paragraph::new(footer_text_at_width(app, area.width))
            .style(Style::default().add_modifier(Modifier::DIM)),
        area,
    );
}

/// The essential fields occupy the first columns; optional status only uses spare room.
pub(crate) fn footer_text(app: &App) -> String {
    footer_text_at_width(app, u16::MAX)
}

fn footer_text_at_width(app: &App, width: u16) -> String {
    let model = escape_single_line_text(&app.info.model);
    let model = if model.is_empty() { "unknown" } else { &model };
    let workspace = escape_single_line_text(&footer_workspace(&app.info.workspace));
    let workspace = if workspace.is_empty() {
        "?"
    } else {
        &workspace
    };
    let context = if app.info.context_input_tokens_pending {
        "ctx ?%".to_string()
    } else if app.info.context_input_tokens_present && app.info.context_window > 0 {
        format!(
            "ctx {}",
            format_context_percentage(app.info.context_input_tokens, app.info.context_window)
        )
    } else {
        "ctx —".to_string()
    };
    let mut warnings = Vec::new();
    if let Some(status) = &app.status {
        warnings.push(escape_single_line_text(status));
    }
    if !matches!(&app.screen, super::super::app::Screen::Observer)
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
    let extras = [
        if app.info.approval_settings.policy == otto_core::approval::ApprovalPolicy::Never {
            "NEVER".to_string()
        } else {
            app.info.approval_mode.label().to_string()
        },
        escape_single_line_text(&app.info.sandbox.status_summary()),
        format!(
            "tokens {}/{}{}",
            format_token_count(app.usage.input_tokens),
            format_token_count(app.usage.output_tokens),
            if app.cache_breakdown_complete == Some(true) && app.usage.input_tokens > 0 {
                format!(
                    " (cached {}, {:.1}%)",
                    format_token_count(app.usage.cached_input_tokens),
                    100.0 * app.usage.cached_input_tokens as f64 / app.usage.input_tokens as f64
                )
            } else {
                String::new()
            }
        ),
        format!(
            "thinking {}",
            if app.info.thinking.is_empty() {
                "default".into()
            } else {
                escape_single_line_text(&app.info.thinking)
            }
        ),
        format!(
            "/session · {}",
            escape_single_line_text(&app.info.session_id)
        ),
    ];
    for extra in extras {
        // Do not show partial fields when the footer has little room.
        if UnicodeWidthStr::width(text.as_str()) + 3 + UnicodeWidthStr::width(extra.as_str())
            > width as usize
        {
            break;
        }
        text.push_str(" | ");
        text.push_str(&extra);
    }
    text
}
