use super::super::backend::{Command, Reply, Request, WORKSPACE_MEMORY_LOCAL_ONLY};
use super::super::interaction::{Action, Activation, Field, View};
use super::approval::Approvals;
use super::choice::{Choice, ChoiceKind};
use super::collection::Agents;
use super::context::Context;
use super::review::Reviews;
use super::workspace_memory::WorkspaceMemory;
use super::{Document, Presenter, Run, Transition};
use otto_runtime::app::{Info, parse_permissions_command};
use otto_runtime::sandbox::info::SandboxReason;

type Factory = fn(&str, &Info, &Catalog) -> Result<Transition, String>;

pub(crate) const WORKSPACE_MEMORY_COMMAND: &str = "/memory workspace";
pub(crate) const WORKSPACE_MEMORY_DESCRIPTION: &str =
    "inspect project memory and the most recent sent request (local TUI)";

fn memory_trend(_: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    Err("/memory-trend is handled by the local TUI".into())
}

/// Workflow stage a command belongs to; variants are in display order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum CommandGroup {
    Help,
    Setup,
    DuringTask,
    ApprovalsAndSandbox,
    Memory,
    Tasks,
    Sessions,
    Exit,
}

impl CommandGroup {
    pub const fn heading(self) -> &'static str {
        match self {
            Self::Help => "Help",
            Self::Setup => "Setup",
            Self::DuringTask => "During a task",
            Self::ApprovalsAndSandbox => "Approvals and sandbox",
            Self::Memory => "Memory",
            Self::Tasks => "Tasks",
            Self::Sessions => "Sessions",
            Self::Exit => "Exit",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Entry {
    pub name: &'static str,
    pub group: CommandGroup,
    pub description: &'static str,
    pub local_only: bool,
    pub factory: Factory,
}

pub(crate) struct Catalog {
    entries: Vec<Entry>,
}

impl Default for Catalog {
    fn default() -> Self {
        {
            let mut catalog = Self {
                entries: Vec::new(),
            };
            for entry in ENTRIES {
                catalog.register(*entry).expect("unique built-in command");
            }
            catalog
        }
    }
}

impl Catalog {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    pub fn register(&mut self, entry: Entry) -> Result<(), String> {
        if self
            .entries
            .iter()
            .any(|existing| existing.name == entry.name)
        {
            return Err(format!("duplicate command: {}", entry.name));
        }
        self.entries.push(entry);
        Ok(())
    }
    pub fn open(&self, line: &str, info: &Info, attached: bool) -> Result<Transition, String> {
        let (mut name, args) = line
            .trim()
            .split_once(char::is_whitespace)
            .map(|(n, a)| (n, a.trim()))
            .unwrap_or((line.trim(), ""));
        if name == "/tasks" && args.is_empty() {
            name = "/task";
        } else if name == "/quit" {
            name = "/exit";
        } else if name == "/auto" {
            name = "/permissions";
        }
        if name == "/memory" {
            match args.split_whitespace().next() {
                Some("workspace") if attached => return Err(WORKSPACE_MEMORY_LOCAL_ONLY.into()),
                Some("workspace") if args != "workspace" => {
                    return Err(format!("usage: {WORKSPACE_MEMORY_COMMAND}"));
                }
                Some("review") if attached && args == "review" => {
                    return management("memory", args);
                }
                _ => {}
            }
        }
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.name == name)
            .ok_or_else(|| format!("unknown command: {line}"))?;
        if attached && entry.local_only {
            return Err(format!("{name}: not available with --attach"));
        }
        (entry.factory)(args, info, self)
    }
}

macro_rules! entry {
    ($group:ident,$name:literal,$desc:literal,$local:expr,$factory:expr) => {
        Entry {
            name: $name,
            group: CommandGroup::$group,
            description: $desc,
            local_only: $local,
            factory: $factory,
        }
    };
}

const ENTRIES: &[Entry] = &[
    entry!(Help, "/help", "show commands", false, help),
    entry!(
        Setup,
        "/init",
        "create a repository AGENTS.md guide",
        false,
        init
    ),
    entry!(Setup, "/login", "authenticate a provider", true, login),
    entry!(
        Setup,
        "/logout",
        "remove provider credentials",
        true,
        logout
    ),
    entry!(
        Setup,
        "/mcp",
        "inspect MCP servers or authenticate one",
        false,
        mcp
    ),
    entry!(
        Setup,
        "/skill",
        "browse or configure skills (Space toggles)",
        false,
        skill
    ),
    entry!(
        DuringTask,
        "/memory-trend",
        "local per-turn numeric trend; json exports snapshot",
        true,
        memory_trend
    ),
    entry!(DuringTask, "/model", "switch models", false, model),
    entry!(
        DuringTask,
        "/thinking",
        "set reasoning effort",
        false,
        thinking
    ),
    entry!(DuringTask, "/context", "inspect context", false, context),
    entry!(DuringTask, "/compact", "compact context", false, compact),
    entry!(
        ApprovalsAndSandbox,
        "/permissions",
        "show or set the approval mode, policy and reviewer",
        false,
        permissions
    ),
    entry!(
        ApprovalsAndSandbox,
        "/approve",
        "open approvals, or allow one exact request",
        false,
        approve
    ),
    entry!(
        ApprovalsAndSandbox,
        "/sandbox",
        "inspect or change sandbox settings",
        false,
        sandbox
    ),
    entry!(
        Memory,
        "/memory",
        "search, inspect, forget or review memories",
        false,
        memory
    ),
    entry!(Memory, "/remember", "remember a record", false, remember),
    entry!(Tasks, "/task", "list, inspect or cancel tasks", false, task),
    entry!(Tasks, "/agents", "browse recorded agents", false, agents),
    entry!(Tasks, "/timers", "list or cancel reminders", false, timers),
    entry!(
        Tasks,
        "/workflows",
        "list workflow definitions",
        false,
        workflows
    ),
    entry!(Sessions, "/new", "start a new session", false, new_session),
    entry!(
        Sessions,
        "/clear",
        "start a new session",
        false,
        clear_session
    ),
    entry!(Sessions, "/resume", "resume a session", false, resume),
    entry!(
        Sessions,
        "/fork",
        "fork the session before a prompt",
        false,
        fork
    ),
    entry!(
        Sessions,
        "/rename",
        "rename the current session",
        false,
        rename
    ),
    entry!(Sessions, "/archive", "archive a session", false, archive),
    entry!(
        Sessions,
        "/delete",
        "permanently delete a session",
        false,
        delete
    ),
    entry!(
        Sessions,
        "/session",
        "show and copy session details",
        false,
        session
    ),
    entry!(
        Sessions,
        "/inputs",
        "list local input IDs, source, delivery and recovery status",
        true,
        input_recovery
    ),
    entry!(
        Sessions,
        "/recover",
        "restore a local input ID as a draft: /recover <id>",
        true,
        input_recovery
    ),
    entry!(
        Sessions,
        "/queue",
        "send a separate turn: /queue <message>",
        false,
        queue
    ),
    entry!(Exit, "/exit", "exit Otto", false, exit),
];

fn queue(_: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    Err("Use /queue <message> in the main composer.".into())
}

fn input_recovery(_: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    push(Document {
        key: "input-recovery".into(),
        title: "Local input recovery".into(),
        text: concat!(
            "Use /inputs in the main composer to list this session's IDs, source, direct/queued/steering delivery and status. ",
            "/recover <id> restores a draft only. Inspect effects before sending again. ",
            "Uncertain local inputs are never automatically replayed; --no-session records last only until exit."
        ).into(),
    })
}

fn push(p: impl Presenter + 'static) -> Result<Transition, String> {
    Ok(Transition::Push(Box::new(p)))
}
fn empty(args: &str) -> Result<(), String> {
    if args.is_empty() {
        Ok(())
    } else {
        Err("unexpected arguments".into())
    }
}
fn query(title: &str, request: Request) -> Result<Transition, String> {
    let retry = (!matches!(request, Request::Command(_))).then(|| request.clone());
    push(RequestPresenter {
        retry,
        title: title.into(),
        request: Some(request),
        text: String::new(),
        loaded: false,
    })
}
fn command(title: &str, command: Command) -> Result<Transition, String> {
    query(title, Request::Command(command))
}
fn help(args: &str, _: &Info, catalog: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    push(Document {
        key: "help".into(),
        title: "Commands".into(),
        text: format!(
            concat!(
                "{}\n\nSession Inspector\n",
                "F5 toggles the read-only inspector without changing the draft.\n",
                "Tab / Shift+Tab switch Context and Timeline; arrows select, Enter opens details, Esc returns.\n",
                "Context retains /context basis, order and search shortcuts. ",
                "Timeline is the current transcript, not historical requests."
            ),
            help_text(catalog.entries())
        ),
    })
}
/// One heading per group followed by its `name  description` lines; groups are
/// separated by a blank line. Entries keep catalog order within a group.
fn help_text(entries: &[Entry]) -> String {
    let mut sections: Vec<String> = Vec::new();
    let mut current: Option<CommandGroup> = None;
    for entry in entries {
        if current != Some(entry.group) {
            current = Some(entry.group);
            sections.push(entry.group.heading().to_string());
        }
        let section = sections.last_mut().expect("heading pushed above");
        section.push_str(&format!("\n{}  {}", entry.name, entry.description));
        if entry.name == "/memory" {
            section.push_str(&format!(
                "\n{WORKSPACE_MEMORY_COMMAND}  {WORKSPACE_MEMORY_DESCRIPTION}"
            ));
        }
    }
    #[cfg(unix)]
    sections
        .push("Terminal\nCtrl+Z  suspend Otto; fg resumes this session and unsent input".into());
    sections.join("\n\n")
}
fn init(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    Ok(Transition::Run(Run::Prompt(
        otto_core::agent::INIT_PROMPT.into(),
    )))
}
fn exit(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    Ok(Transition::Run(Run::Exit))
}
fn new_session(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    command("New session", Command::NewSession)
}
fn clear_session(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    Ok(Transition::Request(Request::Command(Command::NewSession)))
}
fn permissions(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    parse_permissions_command(args, otto_core::approval::ApprovalSettings::default())?;
    command("Approval mode", Command::Permissions(args.into()))
}

fn session(args: &str, info: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    push(super::session_details::SessionDetails::new(info))
}
fn resume(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if args.is_empty() {
        push(Choice::new(ChoiceKind::Resume, ""))
    } else {
        command("Resume", Command::Resume(args.into()))
    }
}
fn fork(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if args.is_empty() {
        push(Choice::new(ChoiceKind::Fork, ""))
    } else {
        command("Fork", Command::Fork(args.into()))
    }
}
fn delete(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if !args.is_empty() {
        return Err("Use /delete and select a session to confirm permanent deletion".into());
    }
    push(Choice::new(ChoiceKind::Delete, ""))
}

fn archive(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if args.is_empty() {
        push(Choice::new(ChoiceKind::Archive, ""))
    } else {
        command("Archive", Command::Archive(args.into()))
    }
}
fn model(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if args.is_empty() {
        push(Choice::new(ChoiceKind::Models, ""))
    } else {
        command("Switch model", Command::SwitchModel(args.into()))
    }
}
fn thinking(args: &str, info: &Info, _: &Catalog) -> Result<Transition, String> {
    match args.split_whitespace().collect::<Vec<_>>().as_slice() {
        [] => push(Choice::new(
            ChoiceKind::Thinking { model: None },
            &info.thinking,
        )),
        [level] if *level != "--save" => command(
            "Reasoning effort",
            Command::SetThinking {
                thinking: (*level).into(),
                save: false,
            },
        ),
        [level, "--save"] if *level != "--save" => command(
            "Reasoning effort",
            Command::SetThinking {
                thinking: (*level).into(),
                save: true,
            },
        ),
        _ => Err("usage: /thinking [LEVEL] [--save]".into()),
    }
}

fn rename(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if args.is_empty() {
        push(Rename)
    } else {
        Ok(Transition::Request(Request::Command(Command::Rename(
            args.into(),
        ))))
    }
}
fn compact(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    Ok(Transition::Run(Run::Compact(args.into())))
}
fn approve(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    match args.split_whitespace().collect::<Vec<_>>().as_slice() {
        [] => push(Approvals::default()),
        [id] => command("Approve request", Command::Approve((*id).into())),
        [id, "always"] => command(
            "Approve persistent request",
            Command::ApproveAlways((*id).into()),
        ),
        _ => Err("usage: /approve [<id> [always]]".into()),
    }
}

fn context(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    push(Context::new())
}
fn agents(args: &str, info: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    push(Agents::new(info.workspace.clone()))
}
fn task(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    management("task", args)
}

fn memory(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    match args {
        "workspace" => push(WorkspaceMemory::default()),
        "review" => push(Reviews::default()),
        _ => management("memory", args),
    }
}
fn remember(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    management("remember", args)
}
fn skill(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if args.is_empty() {
        push(super::skills::Skills::default())
    } else {
        management("skill", args)
    }
}
fn timers(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    management("timers", args)
}
fn workflows(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    query("Workflows", Request::Workflows)
}
fn mcp(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    if let Some(name) = args.strip_prefix("login ") {
        Ok(Transition::Run(Run::McpLogin(name.into())))
    } else {
        management("mcp", args)
    }
}
fn login(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    Ok(Transition::Run(Run::Login(args.into())))
}
fn logout(args: &str, _: &Info, _: &Catalog) -> Result<Transition, String> {
    empty(args)?;
    command("Logout", Command::Logout)
}
fn sandbox_details(info: &otto_runtime::sandbox::info::SandboxInfo) -> String {
    let mut text = format!("{}\n{}", info.summary(), info.bash_boundary());
    for path in &info.inert_read_paths {
        text.push_str(&format!(
            "\nRead exception {path:?}: already readable; no effect."
        ));
    }
    for path in &info.skipped_deny_paths {
        text.push_str(&format!(
            "\nRead denial {path:?}: contains a writable root; not applied."
        ));
    }
    // Older servers report only availability. Do not invent a failure cause.
    if info.reason != SandboxReason::None && !info.reason_code().is_empty() {
        text.push_str(&format!("\nReason: {}", info.reason_code()));
    }
    text
}

fn sandbox(args: &str, info: &Info, _: &Catalog) -> Result<Transition, String> {
    let (sub, args) = args
        .split_once(char::is_whitespace)
        .map(|(s, a)| (s, a.trim()))
        .unwrap_or((args, ""));
    match (sub, args) {
        ("", _) => push(Document {
            key: "sandbox".into(),
            title: "Sandbox".into(),
            text: sandbox_details(&info.sandbox),
        }),
        ("reload", "") => command("Reload sandbox", Command::SandboxReload),
        ("allow", path) if !path.is_empty() => {
            push(Choice::new(ChoiceKind::Allow(path.into()), ""))
        }
        ("network", "") => push(Choice::new(
            ChoiceKind::Network,
            match info.sandbox.network {
                otto_runtime::sandbox::info::SandboxNetwork::Allowed => "allow",
                _ => "deny",
            },
        )),
        ("network", mode @ ("allow" | "deny")) => {
            command("Sandbox network", Command::SandboxNetwork(mode.into()))
        }
        ("exclude", entry) if !entry.is_empty() => Ok(Transition::Request(Request::Command(
            Command::SandboxExclude(otto_runtime::sandbox::config_edit::parse_exclude_entry(
                entry,
            )?),
        ))),
        _ => {
            Err("usage: /sandbox [reload|allow <path>|network [allow|deny]|exclude <entry>]".into())
        }
    }
}

fn management(name: &str, args: &str) -> Result<Transition, String> {
    if matches!(name, "memory" | "remember") {
        return query(
            name,
            Request::Command(Command::MemoryInvocation {
                name: name.into(),
                args: args.into(),
            }),
        );
    }
    use otto_runtime::app::management::Request as M;
    let request = M::parse(name, args)?;
    let mutation = matches!(
        request,
        M::MemoryForget { .. }
            | M::MemoryRestore { .. }
            | M::MemoryState { .. }
            | M::MemoryVerify { .. }
            | M::MemoryPropose { .. }
            | M::MemoryReview { .. }
            | M::Remember { .. }
            | M::SkillSet { .. }
            | M::TimerCancel(_)
            | M::TaskCancel(_)
    );
    query(
        name,
        if mutation {
            Request::Command(Command::Management(request))
        } else {
            Request::Management(request)
        },
    )
}

fn format_workflows(result: &otto_http_client::WorkflowDefinitions) -> String {
    let mut text = if result.definitions.is_empty() {
        "No workflow definitions found in this workspace.".to_owned()
    } else {
        result
            .definitions
            .iter()
            .map(|definition| {
                let name = super::super::backend::workflow_display_text(&definition.name);
                let description =
                    super::super::backend::workflow_display_text(&definition.description);
                if description.is_empty() {
                    name
                } else {
                    format!("{name} — {description}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    if result.diagnostic_count > 0 {
        text.push_str(&format!(
            "\n\nWarning: {} invalid workflow definition(s).",
            result.diagnostic_count.min(100)
        ));
    }
    text
}

struct RequestPresenter {
    retry: Option<Request>,
    title: String,
    request: Option<Request>,
    text: String,
    loaded: bool,
}
impl Presenter for RequestPresenter {
    fn key(&self) -> String {
        format!("command:{}", self.title)
    }
    fn view(&self) -> View {
        View {
            title: self.title.clone(),
            document: self.text.clone(),
            loading: !self.loaded,
            ..Default::default()
        }
    }
    fn start(&mut self) -> Option<Request> {
        self.request.take()
    }
    fn retry(&self) -> Option<Request> {
        self.retry.clone()
    }
    fn activate(&mut self, _: Activation) -> Transition {
        Transition::Stay
    }
    fn receive(&mut self, reply: Reply) -> Transition {
        self.loaded = true;
        self.text = match reply {
            Reply::Operation { message, .. } => message,
            Reply::Management(reply) => {
                otto_runtime::app::management::format_management_reply(&reply)
            }
            Reply::Workflows(result) => format_workflows(&result),
            Reply::AgentDetail {
                row,
                history,
                missing,
            } => {
                let mut text = format!(
                    "{}\nStatus: {}\nResult: {}\nError: {}",
                    row.description, row.status, row.result, row.error
                );
                if missing {
                    text.push_str("\nTranscript unavailable");
                } else {
                    for entry in super::super::entries::entries_from_history(&history).0 {
                        text.push_str(&format!("\n{}\n{}", entry.raw, entry.tool_output));
                    }
                }
                text
            }
            _ => String::new(),
        };
        Transition::Stay
    }
}

struct Rename;
impl Presenter for Rename {
    fn key(&self) -> String {
        "rename".into()
    }
    fn view(&self) -> View {
        View {
            title: "Rename session".into(),
            fields: vec![Field {
                id: "name".into(),
                label: "Session name".into(),
                submit: true,
                max_bytes: 4096,
                ..Default::default()
            }],
            actions: vec![Action {
                id: "save".into(),
                label: "Rename".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    fn activate(&mut self, a: Activation) -> Transition {
        if let Activation::Action { fields, .. } = a {
            let name = fields.get("name").cloned().unwrap_or_default();
            return Transition::Request(Request::Command(Command::Rename(name)));
        }
        Transition::Stay
    }
    fn receive(&mut self, _: Reply) -> Transition {
        Transition::Close
    }
}

#[cfg(test)]
mod workflow_tests {
    use super::*;
    use otto_http_client::{WorkflowDefinitionSummary, WorkflowDefinitions};

    #[test]
    fn lists_names_and_descriptions_without_control_characters() {
        let text = format_workflows(&WorkflowDefinitions {
            definitions: vec![WorkflowDefinitionSummary {
                name: "review\nnow".into(),
                description: "Check\x1b[31m changes".into(),
            }],
            diagnostic_count: 1,
        });
        assert!(text.contains("review now — Check [31m changes"));
        assert!(text.contains("Warning: 1 invalid workflow definition"));
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn memory_trend_is_discoverable_and_local_only() {
        let catalog = Catalog::default();
        let entry = catalog
            .entries()
            .iter()
            .find(|entry| entry.name == "/memory-trend")
            .unwrap();
        assert!(entry.local_only);
        assert!(entry.description.contains("json"));
        let help = catalog.open("/help", &Info::default(), false).unwrap();
        if let Transition::Push(help) = help {
            assert!(help.view().document.contains("/memory-trend"));
        } else {
            panic!("help must open a document");
        }
        for command in ["/memory-trend", "/memory-trend json"] {
            assert!(
                catalog
                    .open(command, &Info::default(), true)
                    .err()
                    .unwrap()
                    .contains("not available with --attach")
            );
        }
    }

    #[test]
    fn empty_catalog_is_actionable() {
        let text = format_workflows(&WorkflowDefinitions {
            definitions: vec![],
            diagnostic_count: 0,
        });
        assert_eq!(text, "No workflow definitions found in this workspace.");
    }
}
