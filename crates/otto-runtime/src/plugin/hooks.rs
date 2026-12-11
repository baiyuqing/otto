//! Sandboxed lifecycle hooks and custom tools on installed, content-authorized packages.
use crate::sandbox::{CommandExecutor, Request, Streams};
use crate::workspace::confined::Workspace;
use otto_core::{
    agent::hooks::{Decision, Hooks, Response},
    config::plugins::{Components, Hook},
    operation::OperationControl,
};
use otto_platform::hex::to_hex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
const MAX_INPUT: usize = 1 << 20;
const MAX_OUTPUT: usize = 64 << 10;
#[derive(Clone)]
struct Package {
    installed: super::Installed,
    root: PathBuf,
    data: PathBuf,
    service: super::Service,
}
pub(crate) fn session_guard(
    lease: crate::failover::LeaseSource,
    workspace: PathBuf,
    closed: CancellationToken,
    managed: bool,
) -> Arc<SessionGuard> {
    Arc::new(SessionGuard {
        inner: crate::failover::CommitGuard::new(lease, workspace),
        closed,
        managed,
    })
}
pub struct SessionGuard {
    inner: crate::failover::CommitGuard,
    closed: CancellationToken,
    managed: bool,
}
impl SessionGuard {
    fn before(&self, event: &str) -> Result<(), String> {
        if self.closed.is_cancelled() && (self.managed || event != "session_end") {
            return Err("session ownership ended".into());
        }
        crate::tool::registry::CallGuard::before(&self.inner)
    }
    fn after(&self, event: &str) -> Result<(), String> {
        self.before(event)?;
        // A hook command can change the workspace, so it is synced as a call with effects.
        crate::tool::registry::CallGuard::after(
            &self.inner,
            otto_core::model::RetrySafety::NonIdempotent,
        )
    }
}

fn validate_command(command: &[String], timeout: &str) -> Result<Duration, String> {
    if command.is_empty() || command[0].is_empty() || command.iter().any(|s| s.contains('\0')) {
        return Err("extension command requires a nonempty argv".into());
    }
    let value = if timeout.is_empty() {
        Duration::from_secs(10)
    } else {
        Duration::from_nanos(
            u64::try_from(otto_core::config::duration::parse_go_duration(timeout)?)
                .map_err(|_| "extension timeout must be positive")?,
        )
    };
    if value.is_zero() || value > Duration::from_secs(300) {
        return Err("extension timeout must be positive and at most 300 seconds".into());
    }
    Ok(value)
}
fn validate_matcher(event: &str, hook: &Hook) -> Result<(), String> {
    if !hook.matcher.is_empty() && !["before_tool", "after_tool"].contains(&event) {
        return Err("hook matcher is only supported for tool events".into());
    }
    if hook.matcher.iter().any(|m| {
        m.is_empty()
            || m.len() > 64
            || m.bytes().filter(|b| *b == b'*').count() > 1
            || !m
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_*-".contains(&b))
    }) {
        return Err("invalid hook matcher; use an exact name or one wildcard".into());
    }
    Ok(())
}
pub(super) fn validate_components(name: &str, components: &Components) -> Result<(), String> {
    if components.version != 1 {
        return Err("dev.otto extension version must be 1".into());
    }
    for (event, hooks) in components.hooks.entries() {
        for hook in hooks {
            lua_handler::validate(&hook.command, hook.lua.as_deref(), &hook.timeout)?;
            validate_matcher(event, hook)?;
        }
    }
    let mut names = std::collections::BTreeSet::new();
    for tool in &components.tools {
        if tool.name.is_empty()
            || !tool
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
            || format!("plugin__{name}__{}", tool.name).len() > 64
            || tool.description.trim().is_empty()
            || tool.description.len() > 1024
            || !tool.input_schema.is_object()
            || !names.insert(&tool.name)
        {
            return Err("invalid or duplicate extension tool".into());
        }
        lua_handler::validate(&tool.command, tool.lua.as_deref(), &tool.timeout)?;
        schema(&tool.input_schema, None)?;
    }
    if let Some(memory) = &components.memory {
        validate_command(&memory.command, &memory.timeout)?;
    }
    Ok(())
}
fn fingerprint_file(workspace: &Path, path: &Path) -> Result<String, String> {
    if std::fs::symlink_metadata(path)
        .map_err(|_| "cannot inspect hook source")?
        .is_symlink()
    {
        return Err("hook source must not be a symlink".into());
    }
    let pinned = Workspace::new(workspace).map_err(|_| "cannot pin hook workspace")?;
    let mut source = pinned.open(path).map_err(|_| "cannot pin hook source")?;
    let mut bytes = Vec::new();
    (&mut source)
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read hook source")?;
    if bytes.len() > MAX_INPUT {
        return Err("hook source exceeds 1 MiB".into());
    }
    Ok(to_hex(&Sha256::digest(bytes)))
}

/// One configured hook in dispatch order: standalone Otto hooks first, then for each
/// trusted package its Otto hooks followed by its Claude-format hooks.
#[derive(Clone)]
enum HookEntry {
    Otto {
        event: String,
        hook: Hook,
        package: Option<Package>,
    },
    Claude {
        /// The Otto event that produces this hook's Claude event; see `claude_hooks::EVENTS`.
        otto_event: &'static str,
        hook: super::claude_hooks::ClaudeHook,
        matcher: super::claude_hooks::matcher::Matcher,
        package: Package,
    },
}

/// A process that exited on its own; a nonzero `exit_code` is reported, not an error.
struct CommandOutput {
    exit_code: i32,
    stdout: String,
    stderr: String,
}

/// The configured command or Lua handler and its execution timeout.
struct Handler<'a> {
    command: &'a [String],
    lua: Option<&'a str>,
    timeout: &'a str,
}

/// The expanded argv, full environment and validated timeout of one hook or tool process.
struct Invocation<'a> {
    argv: Vec<String>,
    environment: Vec<String>,
    timeout: Duration,
    package: Option<&'a Package>,
}

#[derive(Clone)]
pub struct Runtime {
    #[cfg(test)]
    lua_observer: Arc<std::sync::Mutex<Option<Arc<lua_handler_tests::Observer>>>>,
    packages: Vec<Package>,
    hooks: Vec<HookEntry>,
    execution: Execution,
    sources: Vec<(PathBuf, String)>,
}

#[derive(Clone)]
pub struct Execution {
    pub executor: Option<Arc<dyn CommandExecutor>>,
    pub environment: Vec<String>,
    /// Bound `NAME=VALUE` entries per installed package; sent only to that package's commands.
    pub package_environment: std::collections::BTreeMap<String, Vec<(String, String)>>,
    pub workspace: PathBuf,
    pub guard: Option<crate::tool::project_guard::Guard>,
    pub secrets: Vec<String>,
    pub logger: Arc<otto_platform::log::Logger>,
}
impl Runtime {
    pub fn new(
        snapshot: &super::Snapshot,
        home: &Path,
        configured: &otto_core::config::plugins::Hooks,
        execution: Execution,
    ) -> Result<Arc<Self>, String> {
        let service = super::Service::new(home);
        let packages = snapshot
            .packages
            .iter()
            .filter(|p| p.trusted && p.package.has_executables())
            .map(|installed| {
                let root = service.package_path(&installed.digest);
                let package_data_dir = service.ensure_data(&installed.name)?;
                Ok(Package {
                    installed: installed.clone(),
                    root,
                    data: package_data_dir,
                    service: service.clone(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut hooks = Vec::new();
        for (event, entries) in configured.entries() {
            for hook in entries {
                if hook.lua.is_some() {
                    return Err(
                        "Lua hooks require an installed package, not standalone TOML".into(),
                    );
                }
                validate_command(&hook.command, &hook.timeout)?;
                validate_matcher(event, hook)?;
                hooks.push(HookEntry::Otto {
                    event: event.into(),
                    hook: hook.clone(),
                    package: None,
                });
            }
        }
        for package in &packages {
            for (event, entries) in package.installed.package.otto.hooks.entries() {
                for hook in entries {
                    validate_matcher(event, hook)?;
                    hooks.push(HookEntry::Otto {
                        event: event.into(),
                        hook: hook.clone(),
                        package: Some(package.clone()),
                    });
                }
            }
            for hook in &package.installed.package.claude_hooks {
                // Discovery already dropped events that never fire; a stale registry entry
                // written by another Otto version may still hold one.
                let Some(otto_event) = super::claude_hooks::otto_event(&hook.event) else {
                    continue;
                };
                let matcher = super::claude_hooks::matcher::Matcher::parse(&hook.matcher).map_err(
                    |error| {
                        format!(
                            "plugin {}: invalid hook matcher {}: {error}",
                            package.installed.name, hook.matcher
                        )
                    },
                )?;
                hooks.push(HookEntry::Claude {
                    otto_event,
                    hook: hook.clone(),
                    matcher,
                    package: package.clone(),
                });
            }
        }
        let sources = crate::config::layered::command_sources(configured, &execution.workspace)
            .into_iter()
            .map(|path| fingerprint_file(&execution.workspace, &path).map(|digest| (path, digest)))
            .collect::<Result<_, _>>()?;
        Ok(Arc::new(Self {
            #[cfg(test)]
            lua_observer: Default::default(),
            sources,
            packages,
            hooks,
            execution,
        }))
    }
    fn command_environment(&self, package: Option<&Package>) -> Vec<String> {
        let mut environment = self.execution.environment.clone();
        let Some(package) = package else {
            return environment;
        };
        let bound = self
            .execution
            .package_environment
            .get(&package.installed.name)
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.as_str(), value.clone()));
        // Pushed last so a bound value cannot override the package locations.
        let locations = [
            ("PLUGIN_ROOT", package.root.to_string_lossy().into_owned()),
            ("PLUGIN_DATA", package.data.to_string_lossy().into_owned()),
        ];
        for (name, value) in bound.chain(locations.iter().map(|(n, v)| (*n, v.clone()))) {
            let prefix = format!("{name}=");
            environment.retain(|entry| !entry.starts_with(&prefix));
            environment.push(format!("{prefix}{value}"));
        }
        environment
    }
    fn valid(&self, package: Option<&Package>) -> bool {
        self.execution.guard.as_ref().is_none_or(|g| g.valid())
            && self.sources.iter().all(|(path, digest)| {
                fingerprint_file(&self.execution.workspace, path).is_ok_and(|d| d == *digest)
            })
            && package.is_none_or(|p| p.service.authorized(&p.installed.name, &p.installed.digest))
    }
    pub(crate) fn has_hooks(&self) -> bool {
        !self.hooks.is_empty()
    }
    fn redact_json(&self, text: &str) -> String {
        otto_core::agent::redactor::Redactor::new(&self.execution.secrets)
            .redact_json_strings(text)
            .get()
            .to_owned()
    }
    fn redact(&self, text: &str) -> String {
        crate::tool::result::redact_exact_text(text, &self.execution.secrets, "[REDACTED]")
    }
    /// Runs an Otto hook, custom tool or memory command: the JSON `data` on stdin, the
    /// stdout on success. A nonzero exit is `plugin command failed`.
    async fn command(
        &self,
        handler: Handler<'_>,
        package: Option<&Package>,
        data: Value,
        control: &dyn OperationControl,
        guard: Option<&Arc<SessionGuard>>,
    ) -> Result<String, CommandError> {
        let Handler {
            command,
            lua,
            timeout,
        } = handler;
        lua_handler::validate(command, lua, timeout).map_err(CommandError::from)?;
        if let Some(path) = lua {
            return self.lua(path, timeout, package, data, control, guard).await;
        }
        let event = data.get("event").and_then(Value::as_str).unwrap_or("tool");
        let timeout = validate_command(command, timeout).map_err(CommandError::from)?;
        let mut argv = command.to_vec();
        if let Some(package) = package {
            for arg in &mut argv {
                *arg = super::runtime::expand(
                    arg,
                    &package.root,
                    &package.data,
                    package.installed.package.format != "agent-plugins-1.0",
                );
            }
        }
        let input = self.redacted_input(&data)?;
        let invocation = Invocation {
            argv,
            environment: self.command_environment(package),
            timeout,
            package,
        };
        let output = self
            .run_process(invocation, input, event, control, guard)
            .await?;
        if output.exit_code != 0 {
            return Err(CommandError::started("plugin command failed"));
        }
        Ok(output.stdout)
    }
    /// The redacted JSON stdin line for `data`, at most 1 MiB.
    fn redacted_input(&self, data: &Value) -> Result<Vec<u8>, CommandError> {
        let mut input = self.redact_json(&data.to_string()).into_bytes();
        input.push(b'\n');
        // An oversized `turn_end` input drops the turn content so the hook still runs.
        if input.len() > MAX_INPUT && data.pointer("/data/turn").is_some() {
            let mut without_turn = data.clone();
            if let Some(event_data) = without_turn.get_mut("data").and_then(Value::as_object_mut) {
                event_data.remove("turn");
                event_data.insert("turn_omitted".into(), "size".into());
            }
            input = self.redact_json(&without_turn.to_string()).into_bytes();
            input.push(b'\n');
        }
        if input.len() > MAX_INPUT {
            return Err("plugin input exceeds 1 MiB".into());
        }
        Ok(input)
    }
    /// Runs one sandboxed process for `event` and returns how it exited. Errors cover
    /// admission, trust and source checks, an unavailable sandbox, the timeout, a signal and
    /// stdout over 64 KiB; the exit code is left to the caller.
    async fn run_process(
        &self,
        invocation: Invocation<'_>,
        input: Vec<u8>,
        event: &str,
        control: &dyn OperationControl,
        guard: Option<&Arc<SessionGuard>>,
    ) -> Result<CommandOutput, CommandError> {
        let package = invocation.package;
        if control.admission_stop_reason().is_some() {
            return Err("hook operation stopped".into());
        }
        if guard.is_some_and(|g| g.before(event).is_err()) {
            return Err("session ownership lost".into());
        }
        if !self.valid(package) {
            return Err(
                "plugin source changed or project trust revoked; restart after review".into(),
            );
        }
        let Some(executor) = &self.execution.executor else {
            return Err("sandbox execution unavailable".into());
        };
        let timeout = invocation
            .timeout
            .min(control.remaining().unwrap_or(Duration::from_secs(300)));
        let token = control.cancellation_token().child_token();
        let mut stdout = crate::tool::result::RedactingCollector::new(
            MAX_OUTPUT,
            &self.execution.secrets,
            "[REDACTED]",
        );
        let mut stderr = crate::tool::result::RedactingCollector::new(
            MAX_OUTPUT,
            &self.execution.secrets,
            "[REDACTED]",
        );
        let status = {
            let run = executor.execute_with_grace(
                Request {
                    argv: invocation.argv,
                    stdin: Some(input),
                    dir: self.execution.workspace.clone(),
                    env: invocation.environment,
                    report_denials: false,
                    write_scope: crate::sandbox::WriteScope::Workspace,
                },
                Streams {
                    stdout: &mut stdout,
                    stderr: &mut stderr,
                },
                &token,
                Duration::from_secs(1),
            );
            tokio::pin!(run);
            let deadline = tokio::time::sleep(timeout);
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    biased;
                    result=&mut run => break result,
                    _=&mut deadline => { token.cancel(); let _=run.await; return Err(CommandError::stopped(CommandStop::Deadline, "plugin command timed out")); },
                    _=tokio::time::sleep(Duration::from_millis(500)) => if guard.is_some_and(|g|g.before(event).is_err()) || !self.valid(package) {
                        token.cancel();
                        let _=run.await;
                        return Err(CommandError::stopped(CommandStop::Revoked, "plugin source changed or project trust revoked"));
                    },
                }
            }
        };
        if let Err(error) = status.1 {
            return Err(match error {
                crate::sandbox::Error::Closed
                | crate::sandbox::Error::InvalidRequest
                | crate::sandbox::Error::UnsupportedPolicy
                | crate::sandbox::Error::Unavailable(_)
                | crate::sandbox::Error::EnvironmentUnsafe
                | crate::sandbox::Error::ChildLaunch => {
                    CommandError::from("plugin command unavailable")
                }
                crate::sandbox::Error::Cancelled => {
                    CommandError::stopped(CommandStop::Cancelled, "plugin command cancelled")
                }
                _ => CommandError::started("plugin command failed"),
            });
        }
        if status.0.signaled {
            return Err(CommandError::started("plugin command failed"));
        }
        if !self.valid(package) {
            return Err(CommandError::started(
                "plugin source changed during execution",
            ));
        }
        if guard.is_some_and(|g| g.after(event).is_err()) {
            return Err(CommandError::started(
                "session ownership changed during hook execution",
            ));
        }
        stdout.flush();
        stderr.flush();
        if stdout.collector().discarded() != 0 {
            return Err(CommandError::started("plugin output exceeds 64 KiB"));
        }
        Ok(CommandOutput {
            exit_code: status.0.code,
            stdout: String::from_utf8_lossy(stdout.collector().bytes()).into_owned(),
            // Collected up to 64 KiB; the rest is dropped.
            stderr: String::from_utf8_lossy(stderr.collector().bytes()).into_owned(),
        })
    }
    pub fn tools(self: &Arc<Self>) -> Vec<Box<dyn crate::tool::Tool + Send + Sync>> {
        self.packages
            .iter()
            .flat_map(|p| {
                p.installed.package.otto.tools.iter().map(move |t| {
                    Box::new(CommandTool {
                        runtime: self.clone(),
                        package: p.clone(),
                        spec: t.clone(),
                    }) as Box<dyn crate::tool::Tool + Send + Sync>
                })
            })
            .collect()
    }
}

#[derive(Debug)]
enum CommandStop {
    Deadline,
    Cancelled,
    Revoked,
    Other,
}

#[derive(Debug)]
struct CommandError {
    message: String,
    started: bool,
    /// Set where `command` cancels a running process: the outcome of the
    /// operation inside it is unknown.
    stop: Option<CommandStop>,
}
impl CommandError {
    fn started(message: &str) -> Self {
        Self {
            message: message.into(),
            started: true,
            stop: None,
        }
    }
    fn interrupted(message: &str) -> Self {
        Self::stopped(CommandStop::Other, message)
    }
    fn stopped(reason: CommandStop, message: &str) -> Self {
        Self {
            stop: Some(reason),
            ..Self::started(message)
        }
    }
}
impl From<&str> for CommandError {
    fn from(message: &str) -> Self {
        Self {
            message: message.into(),
            started: false,
            stop: None,
        }
    }
}
impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self {
            message,
            started: false,
            stop: None,
        }
    }
}

fn matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        Some((prefix, suffix)) => {
            !suffix.contains('*')
                && name.starts_with(prefix)
                && name.ends_with(suffix)
                && name.len() >= prefix.len() + suffix.len()
        }
        None => pattern == name,
    }
}

struct CommandTool {
    runtime: Arc<Runtime>,
    package: Package,
    spec: otto_core::config::plugins::Tool,
}
#[async_trait::async_trait]
impl crate::tool::Tool for CommandTool {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        otto_core::model::RetrySafety::NonIdempotent
    }
    fn definition(&self) -> otto_core::model::ToolDefinition {
        crate::tool::definition(
            &format!(
                "plugin__{}__{}",
                self.package.installed.name.replace('.', "_"),
                self.spec.name
            ),
            &self.spec.description,
            self.spec.input_schema.clone(),
        )
    }
    fn approval_spec(
        &self,
        arguments: &serde_json::value::RawValue,
    ) -> Result<Option<crate::tool::ApprovalSpec>, otto_core::tool::ToolResult> {
        if !self.runtime.valid(Some(&self.package)) {
            return Err(otto_core::tool::ToolResult::error(
                "Plugin authorization revoked or content changed",
            )
            .not_started());
        }
        let value: Value = serde_json::from_str(arguments.get()).map_err(|_| {
            otto_core::tool::ToolResult::error("invalid plugin tool arguments").not_started()
        })?;
        schema(&self.spec.input_schema, Some(&value))
            .map_err(|e| otto_core::tool::ToolResult::error(e).not_started())?;
        Ok(Some(crate::tool::ApprovalSpec {
            source: "plugin".into(),
            authority: otto_core::approval::Authority::Bounded,
            version: self.package.installed.digest.clone(),
            title: format!("Run {}", self.definition().name),
            details:
                json!({"tool":self.definition().name,"arguments":value,"command":self.spec.command,"lua":self.spec.lua})
                    .to_string(),
            reason: if self.spec.lua.is_some() {
                "Run a pure-computation Lua plugin handler (no host access)".into()
            } else {
                "Execute a plugin command in the current sandbox".into()
            },
            persistent: false,
        }))
    }
    async fn execute(
        &self,
        arguments: &serde_json::value::RawValue,
        cancel: &CancellationToken,
    ) -> otto_core::tool::ToolResult {
        self.invoke(arguments, cancel, json!({})).await
    }
    async fn execute_call(
        &self,
        call: otto_core::tool::ToolCall<'_>,
        cancel: &CancellationToken,
    ) -> otto_core::tool::ToolResult {
        self.invoke(call.arguments,cancel,json!({"tool_call_id":call.tool_call_id,"operation_id":call.operation_id,"attempt":call.attempt})).await
    }
    async fn execute_approved(
        &self,
        call: otto_core::tool::ToolCall<'_>,
        cancel: &CancellationToken,
        request: &otto_core::approval::Request,
    ) -> otto_core::tool::ToolResult {
        self.invoke(
            call.arguments,
            cancel,
            json!({
                "tool_call_id":call.tool_call_id,
                "operation_id":call.operation_id,
                "attempt":call.attempt,
                "session_id":request.scope.session_id,
                "task_id":request.scope.task_id,
                "workspace":request.scope.workspace
            }),
        )
        .await
    }
}

impl CommandTool {
    async fn invoke(
        &self,
        arguments: &serde_json::value::RawValue,
        cancel: &CancellationToken,
        metadata: Value,
    ) -> otto_core::tool::ToolResult {
        if let Err(result) = <Self as crate::tool::Tool>::approval_spec(self, arguments) {
            return result;
        }
        let value: Value = serde_json::from_str(arguments.get()).expect("validated JSON");
        match self
            .runtime
            .command(
                Handler {
                    command: &self.spec.command,
                    lua: self.spec.lua.as_deref(),
                    timeout: &self.spec.timeout,
                },
                Some(&self.package),
                json!({
                    "version":1,
                    "event":"tool",
                    "workspace":self.runtime.execution.workspace,
                    "tool":<Self as crate::tool::Tool>::definition(self).name,
                    "arguments":value,
                    "metadata":metadata
                }),
                cancel,
                None,
            )
            .await
        {
            Ok(output) => {
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Result {
                    content: String,
                    #[serde(default)]
                    is_error: bool,
                }
                match serde_json::from_str::<Result>(&self.runtime.redact_json(&output)) {
                    Ok(result) => otto_core::tool::ToolResult {
                        content: result.content,
                        is_error: result.is_error,
                        ..Default::default()
                    },
                    Err(_) => {
                        otto_core::tool::ToolResult::error("invalid plugin tool JSON response")
                            .transport_unknown()
                    }
                }
            }
            Err(error) => {
                if error.started {
                    otto_core::tool::ToolResult::error(error.message).transport_unknown()
                } else {
                    otto_core::tool::ToolResult::error(error.message).not_started()
                }
            }
        }
    }
}

/// Use the standard validator with all network/filesystem reference resolution disabled.
fn schema(spec: &Value, value: Option<&Value>) -> Result<(), String> {
    let validator = jsonschema::options()
        .build(spec)
        .map_err(|_| "invalid or externally referenced plugin tool schema")?;
    if let Some(value) = value {
        validator
            .validate(value)
            .map_err(|_| "plugin tool arguments do not match input_schema")?;
    }
    Ok(())
}

mod lua_engine;
pub(crate) mod lua_handler;
mod memory_source;
#[cfg(test)]
pub(crate) use memory_source::PluginMemoryService;

mod binding;
mod claude_binding;
#[cfg(test)]
mod claude_binding_tests;
#[cfg(test)]
mod memory_source_tests;
pub(crate) use binding::SessionBinding;

#[cfg(test)]
mod lua_handler_tests;
#[cfg(test)]
mod provider_call_tests;
#[cfg(test)]
pub(super) mod tests;
