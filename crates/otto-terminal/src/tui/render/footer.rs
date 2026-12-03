//! One-row session status and contextual observer discovery.
use super::*;
use crate::tui::app::workflow::Activity;
use crate::tui::layout::{footer_workspace, format_cache_hit_rate, format_context_percentage};

pub(super) fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    frame.render_widget(
        Paragraph::new(footer_text_at_width(app, area.width))
            .style(Style::default().add_modifier(Modifier::DIM)),
        area,
    );
}

/// The essential fields occupy the first columns; optional status only uses spare room.
#[cfg(test)]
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
    let recorded = app.info.recorded_usage;
    let (label, input, output, cached) = match recorded {
        Some(r) => (
            "recorded",
            r.total.input,
            r.total.output,
            r.cached_input_tokens,
        ),
        None => (
            "tokens",
            app.usage.input_tokens,
            app.usage.output_tokens,
            (app.cache_breakdown_complete == Some(true) && app.usage.input_tokens > 0)
                .then_some(app.usage.cached_input_tokens),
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
    let mode = if app.info.approval_settings.policy == otto_core::approval::ApprovalPolicy::Never {
        "NEVER"
    } else {
        app.info.approval_mode.label()
    };
    let extras = [
        format!(" | {mode}"),
        format!(
            " | {}",
            escape_single_line_text(app.info.sandbox.status_summary())
        ),
        format!(" | {total}"),
        usage,
        format!(
            " | thinking {}",
            if app.info.thinking.is_empty() {
                "default".into()
            } else {
                escape_single_line_text(&app.info.thinking)
            }
        ),
        format!(
            " | /session · {}",
            escape_single_line_text(&app.info.session_id)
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
