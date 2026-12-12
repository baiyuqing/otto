//! Plain-text rendering of management replies.
//!
//! The terminal frontends and the HTTP server print the same text for the same
//! [`Reply`](super::Reply), so the formatting lives here and not in a frontend.

use std::fmt::Write as _;

use chrono::Utc;

use crate::mcp::{Era, ServerState};
use crate::schedule::remind::{NO_TIMERS, timer_line};
use crate::skill;

/// Content-only rendering shared by the REPL and TUI management presenters.
pub fn format_management_reply(reply: &crate::app::management::Reply) -> String {
    use crate::app::management::Reply;
    match reply {
        Reply::Tasks(rows) => {
            if rows.is_empty() {
                "No tasks.".into()
            } else {
                rows.iter()
                    .map(|t| format!("{} [{}] {}", t.id, t.status.as_str(), t.description))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        Reply::Task(t) => format!(
            "{} [{}] {}\nResult: {}\nError: {}\nTranscript: {}",
            t.id,
            t.status.as_str(),
            t.description,
            t.result,
            t.error,
            t.session_path
        ),
        Reply::TaskCancelled(id) => format!("Cancelled task: {id}"),
        Reply::SkillManager(inventory) => {
            let rows = inventory
                .skills
                .iter()
                .map(|row| {
                    format!(
                        "{} [preference: {}] {}",
                        row.skill.name,
                        if row.enabled { "enabled" } else { "disabled" },
                        row.skill.description
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            if inventory.global_enabled {
                rows
            } else {
                format!(
                    "Skills globally disabled. Set [skills].enabled = true in Otto config and restart Otto; restarting alone will not enable skills.\n{rows}"
                )
            }
        }
        Reply::SkillInfo(info) => format!(
            "Skill: {}\nDescription: {}\nLocation: {}\nSource: {}\n{}\n\n{}",
            info.skill.name,
            info.skill.description,
            info.skill.directory.display(),
            info.skill.path.display(),
            info.contract_check.as_deref().unwrap_or(""),
            info.body
        ),
        Reply::Skills(catalog) => {
            if catalog.is_empty() {
                "No skills found.".into()
            } else {
                let mut s = "Available skills:".to_string();
                for item in catalog.skills() {
                    s.push_str(&skill_list_line(item));
                }
                s
            }
        }
        Reply::MemoryServiceResult { text: message, .. }
        | Reply::SkillSet(message)
        | Reply::Notice(message)
        | Reply::Usage(message) => message.clone(),
        Reply::SkillDetail {
            skill: found,
            body,
            contract_check,
        } => {
            let contract = contract_check
                .as_ref()
                .map(|v| format!("\n{v}"))
                .unwrap_or_default();
            format!(
                "Skill: {}\nLocation: {}\nDescription: {}{}\n\n{}",
                found.name,
                found.directory.display(),
                found.description,
                contract,
                body.trim_end()
            )
        }
        Reply::McpStatus(rows) => format_mcp_report(rows),
        Reply::Timers(items) => {
            if items.is_empty() {
                NO_TIMERS.into()
            } else {
                let now = Utc::now();
                items
                    .iter()
                    .map(|i| timer_line(i, now))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        Reply::TimerCancelled(item) => format!("canceled {}: {}", item.id, item.message),
    }
}

/// Renders one compact catalog row. Bare `/skill` deliberately lists every
/// available name, but leaves potentially long descriptions and the
/// per-skill contract-check lookup to `/skill <name>` so the TUI does not
/// retain a large, expensive-to-render transcript entry.
fn skill_list_line(skill: &skill::Skill) -> String {
    let contract = if skill.contract.is_some() {
        " [contract]"
    } else {
        ""
    };
    format!("\n- {}{}", skill.name, contract)
}

/// The text of the MCP status rows in `Reply::McpStatus`. `pub` because the
/// REPL `/mcp` command in the frontend also calls it. A free function so the
/// per-state line format has a test that does not need a runner with a real
/// MCP server behind it.
pub fn format_mcp_report(servers: &[crate::mcp::ServerStatus]) -> String {
    if servers.is_empty() {
        return "No MCP servers configured.".to_string();
    }
    let mut out = "MCP servers:".to_string();
    for server in servers {
        let era = match &server.era {
            Some(Era::Modern) => "modern".to_string(),
            Some(Era::Legacy(version)) => format!("legacy {version}"),
            None => "-".to_string(),
        };
        let state = match &server.state {
            ServerState::Connected { tools } => format!("connected ({tools} tools)"),
            ServerState::Connecting => "connecting".to_string(),
            ServerState::Disabled => "disabled".to_string(),
            ServerState::NeedsLogin => "needs login".to_string(),
            ServerState::Failed(message) => format!("failed: {message}"),
        };
        let _ = write!(
            out,
            "\n- {}: {} ({}, {})",
            server.name, state, server.transport, era
        );
    }
    out
}

#[cfg(test)]
#[path = "reply_text_tests.rs"]
mod tests;
