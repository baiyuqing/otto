//! The slash commands `otto acp` runs itself: `/compact [focus]`,
//! `/context`, `/model [provider/model_id]`, `/steer <guidance>`,
//! and `/queue <prompt>`.
//!
//! They are advertised with `available_commands_update` and arrive as the
//! text of an ordinary `session/prompt`. [`parse`] decides whether a prompt is
//! one of them; anything else, including `/compactx` or text that only
//! contains a command, is a normal task prompt. Replies are plain text and never
//! include system prompt, memory or message bodies.

use agent_client_protocol_schema::v1::{
    AvailableCommand, AvailableCommandInput, AvailableCommandsUpdate, SessionUpdate,
    UnstructuredCommandInput,
};
use otto_core::agent::context_report::{ContextReport, SectionKind};
use otto_core::wire::events::WireCompaction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command<'a> {
    Memory { name: &'a str, args: &'a str },
    Context,
    Permissions { args: &'a str },
    Compact { focus: &'a str },
    Model { selector: &'a str },
    Steer { guidance: &'a str },
    Queue { prompt: &'a str },
}

/// `Some` when the whole prompt is one of the supported slash commands.
pub(super) fn parse(text: &str) -> Option<Command<'_>> {
    let text = text.trim_end();
    for name in ["memory", "remember"] {
        if let Some(rest) = text.strip_prefix(&format!("/{name}"))
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return Some(Command::Memory {
                name,
                args: rest.trim(),
            });
        }
    }
    // `/auto` is a hidden alias of `/permissions`.
    if let Some(rest) = text
        .strip_prefix("/permissions")
        .or_else(|| text.strip_prefix("/auto"))
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return Some(Command::Permissions { args: rest.trim() });
    }
    if text == "/context" {
        return Some(Command::Context);
    }
    if let Some(rest) = text.strip_prefix("/model")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return Some(Command::Model {
            selector: rest.trim(),
        });
    }
    if let Some(rest) = text.strip_prefix("/steer")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return Some(Command::Steer {
            guidance: rest.trim(),
        });
    }
    if let Some(rest) = text.strip_prefix("/queue")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return Some(Command::Queue {
            prompt: rest.trim(),
        });
    }
    if let Some(rest) = text.strip_prefix("/compact")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return Some(Command::Compact { focus: rest.trim() });
    }
    None
}

/// The `available_commands_update` sent after `session/new` and `session/load`.
pub(super) fn available_commands() -> SessionUpdate {
    SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(vec![
        AvailableCommand::new(
            "model",
            "Show the session's model, or switch the session to another model by provider/model_id",
        )
        .input(AvailableCommandInput::Unstructured(
            UnstructuredCommandInput::new("optional provider/model_id"),
        )),
        AvailableCommand::new(
            "context",
            "Show what the next request sends, with token counts per part",
        ),
        AvailableCommand::new(
            "compact",
            "Summarize earlier messages to free context; optional focus text",
        )
        .input(AvailableCommandInput::Unstructured(
            UnstructuredCommandInput::new("optional focus"),
        )),
        AvailableCommand::new(
            "memory",
            "Inspect, search, review or change memory; records a local command receipt",
        )
        .input(AvailableCommandInput::Unstructured(
            UnstructuredCommandInput::new("subcommand and parameters"),
        )),
        AvailableCommand::new(
            "remember",
            "Remember a record; records a local command receipt",
        )
        .input(AvailableCommandInput::Unstructured(
            UnstructuredCommandInput::new("options and text"),
        )),
        AvailableCommand::new("steer", "Guide the active task at its next safe boundary").input(
            AvailableCommandInput::Unstructured(UnstructuredCommandInput::new("guidance")),
        ),
        AvailableCommand::new(
            "queue",
            "Queue a separate follow-up prompt for this session",
        )
        .input(AvailableCommandInput::Unstructured(
            UnstructuredCommandInput::new("prompt"),
        )),
        AvailableCommand::new(
            "permissions",
            "Show the approval mode, or set manual|auto|yolo, policy on_request|never or reviewer user|auto_review",
        ),
    ]))
}

pub(super) const CONTEXT_UNAVAILABLE: &str = "The context report is not available in this session.";

/// The `/model` report: the session's effective selector, API type and
/// thinking effort, plus every configured selector a switch may name. The list
/// is what makes the command usable from a chat client, which cannot read the
/// configuration file.
pub(super) fn model_text(
    selector: &str,
    provider_type: &str,
    thinking: &str,
    available: &[String],
) -> String {
    let thinking = if thinking.is_empty() {
        String::new()
    } else {
        format!(", thinking {thinking}")
    };
    let mut lines = vec![format!("Model {selector} (type {provider_type}{thinking})")];
    if available.is_empty() {
        lines.push("No models are configured; add one on the host to switch.".to_string());
    } else {
        lines.push(format!("Configured models: {}", available.join(", ")));
        lines.push("Switch with /model <provider>/<model_id>.".to_string());
    }
    lines.join("\n")
}

/// The error for `/model <id>` with no provider: the hint names the selector form.
pub(super) fn bare_model_hint(model: &str) -> String {
    format!("model `{model}` has no provider; use /model <provider>/<model_id>")
}

/// The `/model <selector>` confirmation. It never claims the model was saved:
/// a session switch leaves the configuration file and every other session
/// unchanged.
pub(super) fn model_switched_text(selector: &str, provider_type: &str) -> String {
    format!("Switched to model {selector} (type {provider_type}).")
}

fn section_name(kind: SectionKind, items: usize) -> String {
    match kind {
        SectionKind::SystemPrompt => "System prompt".into(),
        SectionKind::Tools => format!("Tools (built-in, {items})"),
        SectionKind::McpTools => format!("Tools (MCP, {items})"),
        SectionKind::CompactionSummary => "Compaction summary".into(),
        SectionKind::Memory => "Memory (last turn)".into(),
        SectionKind::Messages => format!("Messages ({items})"),
    }
}

/// Counts only: item labels and texts are not included, for the request items
/// and for the session messages that are not in the next request.
pub(super) fn context_text(report: &ContextReport) -> String {
    let window = match report.context_window {
        0 => "not configured".to_string(),
        tokens => tokens.to_string(),
    };
    let threshold = match report.compaction_threshold {
        0 => "off".to_string(),
        tokens => tokens.to_string(),
    };
    let mut lines = vec![
        format!("Model: {}", report.model),
        format!("Context window: {window}"),
        format!("Automatic compaction threshold: {threshold}"),
        if report.estimate_complete {
            format!("Estimated next request: {} tokens", report.estimated_total)
        } else {
            "Estimated next request: unknown (opaque provider context)".into()
        },
    ];
    if let Some(tokens) = report.reported_input_tokens {
        lines.push(format!("Last reported input: {tokens} tokens"));
    }
    for section in report.sections.iter().filter(|s| !s.items.is_empty()) {
        lines.push(format!(
            "{}: {} tokens",
            section_name(section.kind, section.items.len()),
            section.tokens
        ));
    }
    if let Some(excluded) = report
        .not_in_request
        .as_ref()
        .filter(|excluded| !excluded.items.is_empty())
    {
        let tokens = excluded.items.iter().fold(0_i64, |total, item| {
            total.saturating_add(item.tokens.max(0))
        });
        lines.push(format!(
            "Not in next request: {} session messages, {tokens} tokens",
            excluded.items.len()
        ));
    }
    lines.join("\n")
}

pub(super) fn compaction_text(result: &WireCompaction) -> String {
    if result.noop {
        return "Nothing was compacted: the session has no earlier messages that can be \
                summarized safely."
            .to_string();
    }
    match (result.tokens_before, result.estimated_tokens_after) {
        (Some(before), Some(after)) => format!(
            "Compacted the session context: {before} tokens before, about {after} tokens after (estimated)."
        ),
        (Some(before), None) => {
            format!("Compacted the session context: {before} tokens before.")
        }
        (None, _) => "Compacted the session context.".into(),
    }
}

#[cfg(test)]
mod tests {
    use otto_core::agent::context_exclusion::{ExcludedItem, ExclusionReason, NotInRequest};
    use otto_core::agent::context_report::{ContextItem, ContextSection};

    use super::*;

    #[test]
    fn parse_accepts_only_whole_commands() {
        assert_eq!(parse("/context"), Some(Command::Context));
        assert_eq!(parse("/context \n"), Some(Command::Context));
        assert_eq!(parse("/compact"), Some(Command::Compact { focus: "" }));
        assert_eq!(
            parse("/compact  keep the API \n design "),
            Some(Command::Compact {
                focus: "keep the API \n design"
            })
        );
        assert_eq!(parse("/compact\tx"), Some(Command::Compact { focus: "x" }));
        assert_eq!(
            parse("/steer  finish the current tool call first "),
            Some(Command::Steer {
                guidance: "finish the current tool call first"
            })
        );
        assert_eq!(parse("/steer"), Some(Command::Steer { guidance: "" }));
        assert_eq!(
            parse("/queue  check the implementation "),
            Some(Command::Queue {
                prompt: "check the implementation"
            })
        );
        assert_eq!(parse("/queue"), Some(Command::Queue { prompt: "" }));
        assert_eq!(parse("/model"), Some(Command::Model { selector: "" }));
        assert_eq!(
            parse("/model  chatgpt/terra "),
            Some(Command::Model {
                selector: "chatgpt/terra"
            })
        );
        assert_eq!(
            parse("/model\tchatgpt/terra"),
            Some(Command::Model {
                selector: "chatgpt/terra"
            })
        );
        for text in [
            "/compactx",
            "/reflect",
            "/reflect list",
            "/skill generated",
            "/skill revert example",
            "/contextual question",
            "/context now",
            "please /compact",
            " /context",
            "\t/compact",
            "/Compact",
            "/steerx",
            "/queuex",
            "/skillx",
            "/models",
            "/models work",
            "/modelx",
            "compact",
            "",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn memory_commands_are_local_even_when_invalid_and_never_match_prefixes() {
        for input in [
            "/memory list",
            "/memory invalid",
            "/memory",
            "/remember text",
            "/remember",
        ] {
            assert!(
                matches!(parse(input), Some(Command::Memory { .. })),
                "{input}"
            );
        }
        for input in ["/memoryx list", "/remembered text", "please /memory list"] {
            assert!(parse(input).is_none(), "{input}");
        }
    }

    #[test]
    fn available_commands_advertise_supported_commands() {
        let value = serde_json::to_value(available_commands()).expect("serializes");
        assert_eq!(value["sessionUpdate"], "available_commands_update");
        let commands = value["availableCommands"].as_array().expect("array");
        assert_eq!(commands[0]["name"], "model");
        assert_eq!(commands[0]["input"]["hint"], "optional provider/model_id");
        assert_eq!(commands[1]["name"], "context");
        assert!(commands[1].get("input").is_none());
        assert_eq!(commands[2]["name"], "compact");
        assert_eq!(commands[2]["input"]["hint"], "optional focus");
        assert_eq!(commands[3]["name"], "memory");
        assert_eq!(commands[4]["name"], "remember");
        assert_eq!(commands[5]["name"], "steer");
        assert_eq!(commands[6]["name"], "queue");
        assert_eq!(commands[7]["name"], "permissions");
        assert_eq!(commands.len(), 8);
        assert!(commands.iter().all(|command| command["name"] != "auto"));
        for alias in ["/auto off", "/auto", "/permissions off"] {
            assert!(
                matches!(parse(alias), Some(Command::Permissions { .. })),
                "{alias}"
            );
        }
        assert_eq!(
            parse("/auto off"),
            Some(Command::Permissions { args: "off" })
        );
        assert_eq!(parse("/autox"), None);
        assert_eq!(
            parse("/permissions policy never"),
            Some(Command::Permissions {
                args: "policy never"
            })
        );
        assert_eq!(parse("/permissionsx"), None);
    }

    #[test]
    fn model_text_reports_the_selection_and_every_configured_model() {
        let text = model_text(
            "chatgpt/gpt-5.6-terra",
            "chatgpt",
            "medium",
            &[
                "chatgpt/gpt-5.6-luna".to_string(),
                "chatgpt/gpt-5.6-terra".to_string(),
            ],
        );
        assert_eq!(
            text,
            "Model chatgpt/gpt-5.6-terra (type chatgpt, thinking medium)\n\
             Configured models: chatgpt/gpt-5.6-luna, chatgpt/gpt-5.6-terra\n\
             Switch with /model <provider>/<model_id>."
        );
        let bare = model_text("chatgpt/gpt-5.6-terra", "chatgpt", "", &[]);
        assert_eq!(
            bare,
            "Model chatgpt/gpt-5.6-terra (type chatgpt)\n\
             No models are configured; add one on the host to switch."
        );
        assert_eq!(
            model_switched_text("chatgpt/gpt-5.6-terra", "chatgpt"),
            "Switched to model chatgpt/gpt-5.6-terra (type chatgpt)."
        );
    }

    #[test]
    fn context_text_has_counts_and_no_item_text() {
        let mut report = ContextReport {
            model: "m".into(),
            context_window: 0,
            compaction_threshold: 0,
            estimated_total: 120,
            estimate_complete: true,
            reported_input_tokens: None,
            sections: vec![ContextSection {
                kind: SectionKind::SystemPrompt,
                tokens: 100,
                items: vec![ContextItem {
                    label: "Label".into(),
                    tokens: 100,
                    text: "SECRET-BODY".into(),
                    position: Some(0),
                    prompt_kind: None,
                }],
            }],
            last_sent: None,
            not_in_request: None,
        };
        let text = context_text(&report);
        let base = "Model: m\nContext window: not configured\nAutomatic compaction threshold: off\n\
                    Estimated next request: 120 tokens\nSystem prompt: 100 tokens";
        assert_eq!(text, base);

        // The exclusions add one line with counts, never a label or a text.
        let excluded_item = |label: &str, tokens: i64, text: &str| ExcludedItem {
            label: label.into(),
            tokens,
            reason: ExclusionReason::Summarized,
            text: Some(text.into()),
        };
        report.not_in_request = Some(NotInRequest {
            items: vec![
                excluded_item("session #1 user", 40, "SECRET-OLD-BODY"),
                excluded_item("session #2 assistant", 2, "SECRET-OLD-REPLY"),
            ],
            carried_user_messages: 5,
        });
        assert_eq!(
            context_text(&report),
            format!("{base}\nNot in next request: 2 session messages, 42 tokens")
        );

        // Nothing is appended when nothing is excluded or nothing was computed.
        report.not_in_request = Some(NotInRequest {
            items: Vec::new(),
            carried_user_messages: 5,
        });
        assert_eq!(context_text(&report), base);
    }

    #[test]
    fn compaction_text_covers_noop_estimated_and_unknown_after() {
        let base = WireCompaction {
            tokens_before: Some(900),
            estimated_tokens_after: Some(200),
            ..WireCompaction::default()
        };
        assert!(compaction_text(&base).contains("900 tokens before, about 200 tokens after"));
        let unknown = WireCompaction {
            estimated_tokens_after: None,
            ..base.clone()
        };
        assert_eq!(
            compaction_text(&unknown),
            "Compacted the session context: 900 tokens before."
        );
        let noop = WireCompaction { noop: true, ..base };
        assert!(compaction_text(&noop).starts_with("Nothing was compacted"));
    }
}
