//! The REPL's `/remember` and sub-agent commands.
//!
//! `repl_remember_command` is a free function, not a [`Repl`] method, so
//! `tui::app`'s `/remember` dispatch can call it directly against its own
//! captured-output buffers; [`Repl`]'s own `remember_command` is a thin
//! wrapper over it.

use std::io::Write;
use std::path::Path;
#[cfg(test)]
use std::sync::Arc;
use std::sync::Mutex;

use chrono::Utc;
use otto_config::{McpAuth, McpTransport};
use tokio_util::sync::CancellationToken;

use otto_delivery::schedule::remind::{NO_TIMERS, timer_line};
use otto_subagent::format::{first_runes, one_line, task_line, task_steps};
use otto_subagent::record::{self, TaskRow};

use otto_application::app::management::{format_management_reply, format_mcp_report};

use super::controller::Controller;
use super::login::{SharedWriter, browser_opener};
use super::repl::{Error, Repl};

mod mcp_reports;
pub(crate) use mcp_reports::*;

/// The message printed when no runner carries a registry.
const SUBAGENTS_UNAVAILABLE: &str = "sub-agents are not available";
/// The `/task` argument forms, as the README and the user manual document
/// them. [`super::super::tui`] prints the same line for the same input.
pub(crate) const TASK_USAGE: &str = "usage: /task [<id|name> | cancel <id|name>]";
/// The `/timers` argument forms. Both frontends print it for anything else.
/// What `/timers` reports when the runner registers no timer tools, in the
/// shape [`SUBAGENTS_UNAVAILABLE`] uses for `/tasks`.
pub(crate) const SKILL_USAGE: &str =
    "usage: /skill | /skill <name> | /skill set <name> enabled|disabled";
pub(crate) const MCP_USAGE: &str = "usage: /mcp | /mcp login <server>";

/// One recorded task row in the layout `/agents` prints: parent session, task
/// id, agent name, status, created time, then the same description-or-prompt
/// label [`task_label`](super::super::subagent::format::task_label) builds for
/// [`task_line`]. Trailing padding is trimmed.
fn agent_row_line(row: &TaskRow) -> String {
    let name = if row.agent.is_empty() {
        "(default)"
    } else {
        &row.agent
    };
    let label = if row.description.is_empty() {
        first_runes(&one_line(&row.prompt), 60)
    } else {
        row.description.clone()
    };
    let line = format!(
        "{:<26} {:<4} {:<10} {:<11} {:<20}  {label}",
        row.parent_session, row.task_id, name, row.status, row.created_at
    );
    line.trim_end_matches(' ').to_string()
}

/// `/timers` and `/timers cancel <id>` for both frontends: the `Ok` text is
/// the listing or the confirmation, the `Err` text a usage line or a failed
/// cancel. A free function, not a [`Repl`] method, so `tui::app` renders the
/// same text from its own buffers.
pub(crate) fn timers_report(controller: &Controller, args: &str) -> Result<String, String> {
    use otto_application::app::management::{Reply, Request};
    let request = Request::parse("timers", args)?;
    match controller.management(request)? {
        Reply::Timers(items) => {
            if items.is_empty() {
                return Ok(NO_TIMERS.to_string());
            }
            let now = Utc::now();
            Ok(items
                .iter()
                .map(|item| timer_line(item, now))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Reply::TimerCancelled(item) => Ok(format!("canceled {}: {}", item.id, item.message)),
        _ => unreachable!("timer request returned a different management reply"),
    }
}

pub(crate) fn skill_report(controller: &Controller, args: &str) -> String {
    use otto_application::app::management::Request;
    let request = match Request::parse("skill", args) {
        Ok(r) => r,
        Err(_) => return SKILL_USAGE.to_string(),
    };
    controller
        .management(request)
        .map(|reply| format_management_reply(&reply))
        .unwrap_or_else(|e| e)
}

fn command_error(command: &str, message: impl std::fmt::Display) -> Error {
    Error::Command {
        command: command.to_string(),
        message: message.to_string(),
    }
}

/// A free function, rather than a `Repl` method, so `tui::app`'s `/remember`
/// dispatch can reuse it against its own captured-output buffers instead of a
/// line-oriented `Repl`'s stdout/ stderr.
pub(crate) fn repl_remember_command(
    controller: &Controller,
    args: &str,
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
) -> Result<(), Error> {
    match controller.memory_command("remember", args) {
        Ok(otto_application::app::management::Reply::Usage(message)) => {
            let _ = writeln!(stderr, "{message}");
            Ok(())
        }
        Ok(reply) => {
            let _ = writeln!(stdout, "{}", format_management_reply(&reply));
            Ok(())
        }
        Err(error)
            if error.kind == otto_application::app::management::ManagementErrorKind::Invalid =>
        {
            let _ = writeln!(stderr, "{}", error.message);
            Ok(())
        }
        Err(error) => Err(command_error("/remember", error.message)),
    }
}

impl Repl<'_> {
    pub(super) fn remember_command(&mut self, args: &str) -> Result<(), Error> {
        repl_remember_command(self.controller, args, &mut *self.stdout, &mut *self.stderr)
    }

    pub(super) fn skill_command(&mut self, args: &str) {
        let text = skill_report(self.controller, args);
        if text == SKILL_USAGE || text.starts_with("unknown skill:") || text.starts_with("skill ") {
            let _ = writeln!(self.stderr, "{text}");
        } else {
            let _ = writeln!(self.stdout, "{text}");
        }
    }

    pub(super) fn tasks_command(&mut self) {
        let Some(tasks) = self.controller.subagent_tasks() else {
            let _ = writeln!(self.stderr, "{SUBAGENTS_UNAVAILABLE}");
            return;
        };
        let list = tasks.list();
        if list.is_empty() {
            let _ = writeln!(self.stdout, "no tasks in this session");
            return;
        }
        let now = Utc::now();
        for task in &list {
            let _ = writeln!(self.stdout, "{}", task_line(task, now));
        }
    }

    /// `/agents`: the latest 50 recorded sub-agent tasks, from `tasks.db`,
    /// across every session and process. `None` on the builder's recorder
    /// (no `~/.otto/tasks.db`, or it failed to open) prints the same "no
    /// recorded tasks" line as an empty result, since [`Builder::tasks_list`]
    /// already degrades that way.
    pub(super) fn agents_command(&mut self) {
        let query = record::ListQuery {
            limit: Some(50),
            ..Default::default()
        };
        match self.controller.builder().tasks_list(&query) {
            Ok(result) if result.tasks.is_empty() => {
                let _ = writeln!(self.stdout, "no recorded tasks");
            }
            Ok(result) => {
                for row in &result.tasks {
                    let _ = writeln!(self.stdout, "{}", agent_row_line(row));
                }
            }
            Err(error) => {
                let _ = writeln!(self.stderr, "{error}");
            }
        }
    }

    /// `/timers`: the session's outstanding timers, or one cancelled.
    pub(super) fn timers_command(&mut self, args: &str) {
        match timers_report(self.controller, args) {
            Ok(text) => {
                let _ = writeln!(self.stdout, "{text}");
            }
            Err(text) => {
                let _ = writeln!(self.stderr, "{text}");
            }
        }
    }

    pub(super) fn task_command(&mut self, args: &str) {
        if args.trim().is_empty() {
            self.tasks_command();
            return;
        }
        let Some(tasks) = self.controller.subagent_tasks() else {
            let _ = writeln!(self.stderr, "{SUBAGENTS_UNAVAILABLE}");
            return;
        };
        let fields: Vec<&str> = args.split_whitespace().collect();
        if fields.len() == 2 && fields[0] == "cancel" {
            match tasks.cancel(fields[1]) {
                Ok(()) => {
                    let _ = writeln!(self.stdout, "canceled {}", fields[1]);
                }
                Err(error) => {
                    let _ = writeln!(self.stderr, "{error}");
                }
            }
            return;
        }
        if fields.len() != 1 || fields[0] == "cancel" {
            let _ = writeln!(self.stderr, "{TASK_USAGE}");
            return;
        }
        let id = fields[0];
        let Some(task) = tasks.get(id) else {
            let _ = writeln!(self.stderr, "unknown task: {id}");
            return;
        };
        let _ = writeln!(self.stdout, "{}", task_line(&task, Utc::now()));
        if !task.model.is_empty() {
            let _ = writeln!(self.stdout, "model: {}", task.model);
        }
        if !task.session_path.is_empty() {
            let _ = writeln!(self.stdout, "transcript: {}", task.session_path);
        }
        if let Some(history) = tasks.history(id)
            && !history.is_empty()
        {
            let _ = write!(self.stdout, "{}", task_steps(&history));
        }
        if task.is_final() {
            match task.error.is_empty() {
                false => {
                    let _ = writeln!(self.stdout, "error: {}", task.error);
                }
                true => {
                    let _ = writeln!(self.stdout, "result: {}", task.result);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
