//! One-row session status and contextual observer discovery.
use super::*;
use crate::tui::app::workflow::Activity;
use crate::tui::layout::{footer_workspace, format_cache_hit_rate, format_context_percentage};

pub(super) fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    frame.render_widget(
        Paragraph::new(footer_text(app)).style(Style::default().add_modifier(Modifier::DIM)),
        area,
    );
}

/// Keep status and discovery first: the one-row footer clips its tail on narrow terminals.
pub(crate) fn footer_text(app: &App) -> String {
    let model = escape_single_line_text(&app.info.model);
    let model_label = if model.is_empty() {
        "unknown".to_string()
    } else {
        model
    };
    let recorded = app.info.recorded_usage;
    let (input, output, cached) = recorded.map_or_else(
        || {
            (
                app.usage.input_tokens,
                app.usage.output_tokens,
                (app.cache_breakdown_complete == Some(true) && app.usage.cached_input_tokens > 0)
                    .then_some(app.usage.cached_input_tokens),
            )
        },
        |r| (r.total.input, r.total.output, r.cached_input_tokens),
    );
    let label = if recorded.is_some() {
        "recorded"
    } else {
        "tokens"
    };
    let mut text = format!(
        "{model_label} | {} | {label} {}/{}",
        if app.info.approval_settings.policy == otto_core::approval::ApprovalPolicy::Never {
            "NEVER"
        } else {
            app.info.approval_mode.label()
        },
        format_token_count(input),
        format_token_count(output)
    );
    if let Some(r) = recorded {
        for (scope, pair) in [("main", r.main), ("sub", r.children), ("other", r.other)] {
            if scope != "other" || pair != Default::default() {
                text.push_str(&format!(
                    " {scope} {}/{}",
                    format_token_count(pair.input),
                    format_token_count(pair.output)
                ));
            }
        }
    }
    if let Some(cached) = cached {
        text.push_str(&format!(" (cached {}", format_token_count(cached)));
        if let Some(rate) = format_cache_hit_rate(cached, input) {
            text.push_str(&format!(", {rate}"));
        }
        text.push(')');
    }
    if app.info.context_input_tokens_pending {
        text.push_str(" | ctx ?%");
    } else if app.info.context_input_tokens_present && app.info.context_window > 0 {
        text.push_str(&format!(
            " | ctx {}",
            format_context_percentage(app.info.context_input_tokens, app.info.context_window)
        ));
    }
    let thinking = if app.info.thinking.is_empty() {
        "default".to_string()
    } else {
        escape_single_line_text(&app.info.thinking)
    };
    text.push_str(&format!(
        " | {} | {thinking} | {}",
        app.info.sandbox.status_summary(),
        escape_single_line_text(&footer_workspace(&app.info.workspace))
    ));
    if !app.info.session_id.is_empty() {
        text.push_str(" | ");
        text.push_str(&escape_single_line_text(&app.info.session_id));
    }
    if !matches!(&app.screen, super::super::app::Screen::Observer)
        && app
            .tasks
            .iter()
            .any(|task| matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
    {
        text = format!(
            "Press {} to view sub-agent observer | {text}",
            app.observer.bindings.entry_label
        );
    }
    if app.connected {
        let hint = match app.workflow.activity {
            Activity::Known { waiting, .. } if waiting > 0 => Some("workflow waiting"),
            Activity::Known { running, .. } if running > 0 => Some("workflow running"),
            _ => None,
        };
        if let Some(hint) = hint {
            let shortcut = if app.observer.bindings.workflow_available() {
                " · F7 to view"
            } else {
                ""
            };
            text = format!("{hint}{shortcut} | {text}");
        }
    }
    match &app.status {
        Some(status) => format!("{} | {text}", escape_single_line_text(status)),
        None => text,
    }
}
