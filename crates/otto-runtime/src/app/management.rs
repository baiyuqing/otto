//! Shared command parsing and management operations used by frontends.
use crate::app::Controller;
use crate::skill;
use std::sync::Arc;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SkillManager {
    /// Latest persisted global execution switch, independent of row preferences.
    pub global_enabled: bool,
    pub skills: Vec<ManagedSkill>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ManagedSkill {
    pub skill: skill::Skill,
    pub enabled: bool,
    pub loaded: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SkillInfo {
    pub skill: skill::Skill,
    pub body: String,
    pub contract_check: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Request {
    Remember {
        scope: String,
        kind: String,
        key: String,
        text: String,
    },
    Skills,
    SkillManager,
    SkillInfo(String),
    SkillDetail(String),
    SkillSet {
        name: String,
        enabled: bool,
    },
    McpStatus,
    Timers,
    TimerCancel(String),
    Tasks,
    Task(String),
    TaskCancel(String),
}

#[derive(Debug, Clone)]
pub enum Reply {
    Skills(skill::Catalog),
    SkillManager(SkillManager),
    SkillInfo(SkillInfo),
    SkillDetail {
        skill: skill::Skill,
        body: String,
        contract_check: Option<String>,
    },
    SkillSet(String),
    McpStatus(Vec<crate::mcp::ServerStatus>),
    Timers(Vec<crate::schedule::remind::StoredReminder>),
    TimerCancelled(crate::schedule::remind::StoredReminder),
    Tasks(Vec<crate::app::Task>),
    Task(crate::app::Task),
    TaskCancelled(String),
    MemoryServiceResult {
        status: otto_core::session::local_command::LocalCommandStatus,
        text: String,
    },
    Notice(String),
    Usage(String),
}

impl Request {
    pub fn parse(command: &str, args: &str) -> Result<Self, String> {
        let fields: Vec<&str> = args.split_whitespace().collect();
        let usage = match command {
            "remember" => "usage: /remember [--scope user|workspace] [--kind K] [--key K] <text>",
            "skill" => "usage: /skill | /skill <name> | /skill set <name> enabled|disabled",
            "mcp" => "usage: /mcp",
            "timers" => "usage: /timers [cancel <id>]",
            "tasks" => "usage: /tasks",
            "task" => "usage: /task [<id|name> | cancel <id|name>]",
            _ => return Err(format!("unknown management command: {command}")),
        };
        let invalid = || usage.to_string();
        Ok(match command {
            "remember" => {
                let (mut scope, mut kind, mut key) =
                    (String::new(), "note".to_string(), String::new());
                let mut remaining = args;
                loop {
                    let trimmed = remaining.trim();
                    let Some((flag, rest)) = trimmed.split_once(char::is_whitespace) else {
                        remaining = trimmed;
                        break;
                    };
                    let Some(value_and_rest) = (match flag {
                        "--scope" | "--kind" | "--key" => Some(rest.trim_start()),
                        _ => None,
                    }) else {
                        remaining = trimmed;
                        break;
                    };
                    let Some((value, tail)) = value_and_rest.split_once(char::is_whitespace) else {
                        return Err(invalid());
                    };
                    match flag {
                        "--scope" => scope = value.to_string(),
                        "--kind" => kind = value.to_string(),
                        "--key" => key = value.to_string(),
                        _ => unreachable!(),
                    }
                    remaining = tail.trim_start();
                }
                let text = remaining.trim();
                if text.is_empty() {
                    return Err(invalid());
                }
                Request::Remember {
                    scope: if scope.is_empty() {
                        "workspace".into()
                    } else {
                        scope
                    },
                    kind,
                    key,
                    text: text.to_string(),
                }
            }
            "skill" => match fields.as_slice() {
                [] => Request::Skills,
                ["set", name, state] => match *state {
                    "enabled" => Request::SkillSet {
                        name: (*name).into(),
                        enabled: true,
                    },
                    "disabled" => Request::SkillSet {
                        name: (*name).into(),
                        enabled: false,
                    },
                    _ => return Err(invalid()),
                },
                [name] => Request::SkillDetail((*name).into()),
                _ => return Err(invalid()),
            },
            "mcp" => {
                if fields.is_empty() {
                    Request::McpStatus
                } else {
                    return Err(invalid());
                }
            }
            "timers" => match fields.as_slice() {
                [] => Request::Timers,
                ["cancel", id] => Request::TimerCancel((*id).into()),
                _ => return Err(invalid()),
            },
            "tasks" => {
                if !fields.is_empty() {
                    return Err(invalid());
                }
                Request::Tasks
            }
            "task" => match fields.as_slice() {
                [] => Request::Tasks,
                ["cancel", id] => Request::TaskCancel((*id).into()),
                [id] if *id != "cancel" => Request::Task((*id).into()),
                _ => return Err(invalid()),
            },
            _ => unreachable!(),
        })
    }
}

impl Controller {
    /// Exact current session destination; never redirects a producer after /new.
    pub fn notification_mailbox(&self) -> Option<Arc<dyn otto_core::mailbox::Mailbox>> {
        self.current_runner()
            .map(|runner| Arc::clone(runner.mailbox()))
    }

    pub fn subagent_tasks(&self) -> Option<Arc<crate::subagent::tasks::Tasks>> {
        self.current_runner()?.tasks().cloned()
    }

    /// `/remember` against a selected memory service. The caller is a
    /// synchronous management thread, so the async client call is driven with
    /// `block_in_place` as `otto_storage::worker::blocking` does.
    pub(super) fn remember_with_service(
        &self,
        scope: &str,
        kind: String,
        key: String,
        text: String,
    ) -> Result<Reply, String> {
        use otto_core::memory::{Completion, Content, ItemState, Origin};
        let wiring = self.memory_wiring();
        let runner_client = self
            .current_runner()
            .and_then(|runner| runner.memory_client.clone());
        let client = match runner_client.or_else(|| wiring.client.clone()) {
            Some(client) if wiring.usable => client,
            _ => return Err("memory is not available".into()),
        };
        let mut context = self.memory_context(Origin::Human);
        match scope {
            "workspace" => {}
            "user" => {
                context.write_scope = context
                    .scopes
                    .iter()
                    .find(|scope| scope.namespace == "user")
                    .cloned()
            }
            "organization" if context.organization_id.is_some() => {
                context.write_scope = context
                    .scopes
                    .iter()
                    .find(|scope| scope.namespace == "organization")
                    .cloned()
            }
            _ => {
                return Ok(Reply::Usage(format!(
                    "unknown scope {scope:?}, want user or workspace (organization requires a tenant-aware host)"
                )));
            }
        }
        let mut metadata = std::collections::BTreeMap::new();
        let authoritative_key = (!key.is_empty()).then(|| key.clone());
        for (name, value) in [("kind", kind), ("key", key)] {
            if !value.is_empty() {
                metadata.insert(name.to_string(), value);
            }
        }
        if context.organization_id.is_some() {
            metadata.remove("key");
        }
        let request = otto_core::memory::RememberRequest {
            key: authoritative_key,
            context,
            request_id: crate::memory::new_id().map_err(|e| e.to_string())?,
            content: Content::Text(text),
            target: None,
            metadata,
        };
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| "memory service requires an async runtime".to_string())?;
        if handle.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
            return Err("memory service requires a multi-thread runtime".into());
        }
        let cancel = tokio_util::sync::CancellationToken::new();
        let receipt = tokio::task::block_in_place(|| {
            if scope == "organization" {
                handle.block_on(client.remember_organization_human(&request, &cancel))
            } else {
                handle.block_on(client.remember(&request, &cancel))
            }
        })
        .map_err(|e| e.to_string())?;
        let pending = matches!(
            receipt.completion,
            Completion::Pending | Completion::Running
        );
        let mut line = match receipt.items.first() {
            Some(item) => {
                let state = match item.state {
                    ItemState::Applied => "applied",
                    ItemState::NoChange => "no_change",
                    ItemState::Skipped => "skipped",
                    ItemState::Failed => "failed",
                    ItemState::Unknown => "unknown",
                };
                match &item.reference {
                    Some(r) => format!(
                        "remembered {} (scope={}/{}, state={state})",
                        r.id, r.scope.namespace, r.scope.id
                    ),
                    None => format!("remember request {} (state={state})", receipt.request_id),
                }
            }
            None => format!(
                "remember request {} accepted (completion={:?})",
                receipt.request_id, receipt.completion
            ),
        };
        if pending {
            line.push_str(" pending");
        }
        use otto_core::session::local_command::LocalCommandStatus;
        let status = if pending {
            LocalCommandStatus::Pending
        } else if receipt.completion == Completion::Failed
            || receipt
                .items
                .iter()
                .any(|item| item.state == ItemState::Failed)
        {
            LocalCommandStatus::Error
        } else if receipt.completion == Completion::Unknown
            || receipt.items.is_empty()
            || receipt
                .items
                .iter()
                .any(|item| item.state == ItemState::Unknown)
        {
            LocalCommandStatus::Pending
        } else {
            LocalCommandStatus::Success
        };
        Ok(Reply::MemoryServiceResult { status, text: line })
    }

    pub fn management(&self, request: Request) -> Result<Reply, String> {
        self.management_typed(request)
            .map_err(|error| error.message)
    }

    /// The skill, MCP, timer and task requests, whose failures are text.
    pub(super) fn other_request(&self, request: Request) -> Result<Reply, String> {
        use Request::*;
        match request {
            Skills => Ok(Reply::Skills(self.skills())),
            SkillManager => self.managed_skills().map(Reply::SkillManager),
            SkillInfo(name) => {
                let catalog = self.discovered_skills();
                let found = catalog
                    .lookup(&name)
                    .ok_or_else(|| format!("unknown skill: {name}"))?;
                let body = skill::load(found).map_err(|e| format!("skill {name}: {e}"))?;
                let contract_check = found.contract.as_ref().and_then(|_| {
                    self.skill_checker()
                        .map(|c| format!("Contract check: {}", c.display(found)))
                });
                Ok(Reply::SkillInfo(crate::app::management::SkillInfo {
                    skill: found.clone(),
                    body,
                    contract_check,
                }))
            }
            SkillDetail(name) => {
                let catalog = self.skills();
                let found = catalog
                    .lookup(&name)
                    .ok_or_else(|| format!("unknown skill: {name}"))?;
                let body = skill::load(found).map_err(|e| format!("skill {name}: {e}"))?;
                let contract_check = found.contract.as_ref().and_then(|_| {
                    self.skill_checker()
                        .map(|c| format!("Contract check: {}", c.display(found)))
                });
                Ok(Reply::SkillDetail {
                    skill: found.clone(),
                    body,
                    contract_check,
                })
            }
            SkillSet { name, enabled } => {
                crate::config::set_skill_disabled_file(
                    &self.builder().config_path,
                    &name,
                    !enabled,
                )
                .map_err(|e| format!("skill {name}: {e}"))?;
                Ok(Reply::SkillSet(format!(
                    "skill {name} preference is {}; restart Otto to apply the active catalog (activation also requires [skills].enabled = true)",
                    if enabled { "enabled" } else { "disabled" }
                )))
            }
            Tasks => Ok(Reply::Tasks(
                self.tasks().map(|t| t.list()).unwrap_or_default(),
            )),
            Task(id) => self
                .tasks()
                .and_then(|t| t.get(&id))
                .map(Reply::Task)
                .ok_or_else(|| "task not found".into()),
            TaskCancel(id) => {
                self.tasks()
                    .ok_or_else(|| "task not found".to_string())?
                    .cancel(&id)?;
                Ok(Reply::TaskCancelled(id))
            }
            McpStatus => Ok(Reply::McpStatus(self.mcp())),
            Timers => {
                let reminders = self
                    .reminders()
                    .ok_or_else(|| "timers are not available".to_string())?;
                Ok(Reply::Timers(reminders.list()))
            }
            TimerCancel(id) => {
                let reminders = self
                    .reminders()
                    .ok_or_else(|| "timers are not available".to_string())?;
                Ok(Reply::TimerCancelled(reminders.cancel(&id)?))
            }
            Remember { .. } => unreachable!("remember is handled by management_typed"),
        }
    }
}

mod management_dispatch;
mod management_error;
mod reply_text;

pub use management_error::{ManagementError, ManagementErrorKind};
pub use reply_text::{format_management_reply, format_mcp_report};

#[cfg(test)]
mod tests;
