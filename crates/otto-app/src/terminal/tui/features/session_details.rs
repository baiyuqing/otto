//! Session details and clipboard actions stay on the terminal client, including attach.
use super::{Presenter, Transition};
use crate::terminal::tui::backend::Reply;
use crate::terminal::tui::interaction::{Action, Activation, View};
use crate::terminal::tui::layout::{format_cache_hit_rate, format_token_count};
use otto_application::app::Info;

pub(super) struct SessionDetails {
    session_id: String,
    details: String,
    feedback: Option<String>,
    copy: fn(&str) -> std::io::Result<()>,
}

impl SessionDetails {
    pub(super) fn new(info: &Info) -> Self {
        Self {
            session_id: info.session_id.clone(),
            details: format!(
                "{}\nID: {}\nWorkspace: {}\nModel: {} (type {})\nReasoning: {}\nApproval: {}\nSandbox: {}\n{}{}",
                info.session_name,
                info.session_id,
                info.workspace,
                info.model_selector,
                info.provider_type,
                info.thinking,
                info.approval_mode.label(),
                info.sandbox.status_summary(),
                cumulative_usage(info),
                info.forked_from
                    .as_ref()
                    .map(|origin| format!("\nForked from: {}", origin.session_id))
                    .unwrap_or_default()
            ),
            feedback: None,
            copy: crate::terminal::tui::selection::copy,
        }
    }
}

/// Recorded ledger totals are authoritative. Legacy snapshots do not report
/// cache completeness, so never infer a measured cache share from their zeroes.
fn cumulative_usage(info: &Info) -> String {
    let Some(recorded) = info.recorded_usage else {
        return format!(
            "Cumulative usage (input/output): {}/{} (cached unknown)",
            info.usage.input_tokens, info.usage.output_tokens
        );
    };
    let mut text = format!(
        "Cumulative usage (recorded input/output): {}/{}",
        format_token_count(recorded.total.input),
        format_token_count(recorded.total.output)
    );
    for (scope, pair) in [
        ("main", recorded.main),
        ("sub", recorded.children),
        ("other", recorded.other),
    ] {
        if scope != "other" || pair != Default::default() {
            text.push_str(&format!(
                "\n  {scope} {}/{}",
                format_token_count(pair.input),
                format_token_count(pair.output)
            ));
        }
    }
    match recorded.cached_input_tokens {
        Some(cached) => {
            text.push_str(&format!("\n  cached {}", format_token_count(cached)));
            if let Some(rate) = format_cache_hit_rate(cached, recorded.total.input) {
                text.push_str(&format!(", {rate}"));
            }
        }
        None => text.push_str("\n  cached unknown"),
    }
    text
}

impl Presenter for SessionDetails {
    fn key(&self) -> String {
        "session".into()
    }

    fn view(&self) -> View {
        View {
            title: "Session".into(),
            document: self.details.clone(),
            actions: [
                ("session-copy-id", "Copy Session ID"),
                ("session-copy-details", "Copy all displayed details"),
            ]
            .into_iter()
            .map(|(id, label)| Action {
                id: id.into(),
                label: label.into(),
                enabled: true,
                ..Default::default()
            })
            .collect(),
            default_action: Some("session-copy-id".into()),
            vertical_actions: true,
            notice: self.feedback.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, activation: Activation) -> Transition {
        match activation {
            Activation::Back => return Transition::Close,
            Activation::Action { id, .. } => {
                let (payload, label) = match id.as_str() {
                    "session-copy-id" => (&self.session_id, "Session ID"),
                    "session-copy-details" => (&self.details, "All displayed details"),
                    _ => return Transition::Stay,
                };
                self.feedback = Some(match (self.copy)(payload) {
                    Ok(()) => format!("{label} copied."),
                    Err(error) => format!(
                        "Copy failed: {error}. Check your terminal host's clipboard helper and retry."
                    ),
                });
            }
            _ => {}
        }
        Transition::Stay
    }

    fn receive(&mut self, _: Reply) -> Transition {
        Transition::Stay
    }
}

#[cfg(test)]
#[path = "session_details_tests.rs"]
mod tests;
