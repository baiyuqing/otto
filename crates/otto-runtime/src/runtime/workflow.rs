//! Durable workflow composition using the existing child-agent runtime.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use nix::fcntl::{Flock, FlockArg};
use otto_core::config::resolve::Runtime;
use otto_core::session::{CURRENT_VERSION, Header, Session};

use crate::runtime::builder::{Builder, MemoryHandle, Runner, SharedSession};
use crate::subagent::runner::{Runner as SubagentRunner, StartRequest};
use crate::subagent::tasks::TaskStatus;
use crate::workflow::service::{Catalog, DefinitionSource, DiskDefinitions};
use crate::workflow::tool::{Compose, ControllerSlot};
use crate::workflow::{Attempt, Controller, DeadlinePolicy, Executor, RuntimeIdentity};
use otto_core::config::agents::AgentsRuntime;
use otto_core::mailbox::Mailbox;
use otto_platform::deadline::Control;
use otto_platform::random::random_id;

/// A step transcript's store and the attempt's recorded path disagree.
const TRANSCRIPT_PATH_MISMATCH: &str = "workflow transcript path mismatch";

struct AgentExecutor {
    owner: Arc<Runner>,
    runner: Arc<SubagentRunner>,
    workspace: String,
    runtime: RuntimeIdentity,
    /// The passphrase session repository of a process that encrypts
    /// transcripts: step transcripts are then created through it as
    /// `.jsonl.ottoenc` files. `None` writes plaintext `.jsonl` files.
    encrypted: Option<Arc<dyn otto_session::SessionRepository>>,
}

#[async_trait::async_trait]
impl Executor for AgentExecutor {
    async fn execute(&self, attempt: Attempt, control: &Control) -> Result<String, String> {
        let header = Header {
            version: CURRENT_VERSION,
            id: attempt.session_id,
            workspace: self.workspace.clone(),
            profile: self.runtime.profile.clone(),
            provider: self.runtime.provider.clone(),
            model: self.runtime.model.clone(),
            created_at: Utc::now(),
        };
        let store: Arc<dyn otto_session::SessionHandle> = match &self.encrypted {
            // The file is written with the step's first record.
            Some(sessions) => {
                sessions.create_lazy(Path::new(&attempt.transcript_root), header, None)?
            }
            None => Arc::new(
                otto_session::Store::create(&attempt.transcript_root, header)
                    .map_err(|error| error.to_string())?,
            ),
        };
        // An encrypted store is created lazily and has no path before its
        // first write; the path it writes is checked again after the run.
        let expected = attempt.transcript_path.clone();
        let path_matches = |store: &dyn otto_session::SessionHandle| {
            let path = store.path();
            path == expected || (self.encrypted.is_some() && path.is_empty())
        };
        if !path_matches(store.as_ref()) {
            let _ = otto_session::SessionHandle::close(store.as_ref());
            return Err(TRANSCRIPT_PATH_MISMATCH.to_string());
        }
        let transcript: Arc<dyn Session + Send + Sync> = store.clone();
        let definition = crate::subagent::Definition {
            name: attempt.agent_definition.name,
            description: attempt.agent_definition.description,
            tools: attempt.agent_definition.tools,
            model: attempt.agent_definition.model,
            context: attempt.agent_definition.context,
            write_policy: attempt.agent_definition.write_policy.as_subagent(),
            write_paths: attempt.agent_definition.write_paths,
            body: attempt.agent_definition.body,
            directory: PathBuf::new(),
            path: PathBuf::new(),
            is_skill_derived: false,
        };
        let task = self
            .runner
            .run_with_definition_control(
                StartRequest {
                    prompt: attempt.prompt,
                    description: attempt.step_id,
                    agent: attempt.agent,
                    context: "fresh".to_string(),
                    ..StartRequest::default()
                },
                transcript,
                definition,
                control,
                attempt.budget,
            )
            .await;
        let written = path_matches(store.as_ref());
        let close = otto_session::SessionHandle::close(store.as_ref());
        let task = task?;
        close?;
        if !written {
            return Err(TRANSCRIPT_PATH_MISMATCH.to_string());
        }
        match task.status {
            TaskStatus::Succeeded => Ok(task.result),
            TaskStatus::Canceled => Err("context canceled".to_string()),
            TaskStatus::Failed | TaskStatus::Unavailable => Err(task.error),
            TaskStatus::Interrupted => Err(if task.error.is_empty() {
                "workflow child was interrupted".to_string()
            } else {
                task.error
            }),
            TaskStatus::Queued | TaskStatus::Running => {
                Err("workflow child did not reach a terminal state".to_string())
            }
        }
    }

    fn transcript_suffix(&self) -> &'static str {
        self.encrypted
            .as_ref()
            .map_or(otto_session::PLAINTEXT_TRANSCRIPT_SUFFIX, |sessions| {
                sessions.transcript_suffix()
            })
    }

    async fn close(&self) {
        self.owner.close();
        self.owner.session().close_resources().await;
    }
}

pub async fn build_controller(
    builder: Arc<Builder>,
    runtime: &Runtime,
    stderr: &mut (dyn Write + Send),
) -> Result<Arc<Controller>, String> {
    let controller = shared_controller(&builder, runtime, stderr).await?;
    controller.reserve().map_err(|error| error.to_string())?;
    Ok(controller)
}

/// The workspace's workflow controller when one has been composed. Every
/// composition path (`build_controller`, a session's runner build) fills the
/// same cell, so this is the single controller of the builder's workspace.
pub fn current(builder: &Builder) -> Option<Arc<Controller>> {
    builder.workflows.get().cloned()
}

/// Join active workflow boundaries before an owning frontend exits.
pub async fn close(builder: &Builder) {
    if let Some(controller) = current(builder) {
        controller.close().await;
    }
}

pub(crate) async fn shared_controller(
    builder: &Builder,
    runtime: &Runtime,
    stderr: &mut (dyn Write + Send),
) -> Result<Arc<Controller>, String> {
    // An Err is not stored: a lock held by another process may be released
    // later, so the next call composes again.
    builder
        .workflows
        .get_or_try_init(|| Box::pin(compose_controller(builder, runtime, stderr)))
        .await
        .cloned()
}

/// The workflow controller slot of one parent runner's workflow tools. On
/// success the session's lifecycle notices are bound here; on failure the
/// slot keeps a composer and the first workflow call composes again.
pub(crate) async fn session_slot(
    builder: &Builder,
    runtime: &Runtime,
    session: &SharedSession,
    mailbox: Arc<dyn Mailbox>,
    warnings: &mut (dyn Write + Send),
) -> ControllerSlot {
    match shared_controller(builder, runtime, warnings).await {
        Ok(controller) => {
            bind_notices(builder, &controller, session, &mailbox);
            ControllerSlot::Ready(controller)
        }
        Err(_) => ControllerSlot::Unavailable(Box::new(SessionComposer {
            builder: builder.workflow_composer(),
            runtime: runtime.clone(),
            session: session.clone(),
            mailbox,
        })),
    }
}

/// Binds `session`'s lifecycle notices to `controller`, except for a
/// `--no-session` process, which has no durable session to deliver to.
fn bind_notices(
    builder: &Builder,
    controller: &Arc<Controller>,
    session: &SharedSession,
    mailbox: &Arc<dyn Mailbox>,
) {
    if !builder.no_session {
        crate::runtime::workflow_notifications::bind(controller, session.clone(), mailbox);
    }
}

/// Composes the controller for a session whose runner was built while
/// composition failed.
struct SessionComposer {
    /// A copy of the runner's builder; it shares the builder's controller
    /// cell, so a composition here is the workspace's one controller.
    builder: Builder,
    runtime: Runtime,
    session: SharedSession,
    mailbox: Arc<dyn Mailbox>,
}

#[async_trait::async_trait]
impl Compose for SessionComposer {
    async fn compose(&self) -> Result<Arc<Controller>, String> {
        // A tool call has no terminal to write to; build warnings go to the
        // process log, which interactive frontends discard.
        let mut warnings = Vec::new();
        let controller = shared_controller(&self.builder, &self.runtime, &mut warnings).await;
        for line in String::from_utf8_lossy(&warnings).lines() {
            self.builder
                .logger
                .warn("workflow_compose_warning", &[("warning", line.to_string())]);
        }
        let controller = controller?;
        bind_notices(&self.builder, &controller, &self.session, &self.mailbox);
        Ok(controller)
    }
}

async fn compose_controller(
    builder: &Builder,
    runtime: &Runtime,
    stderr: &mut (dyn Write + Send),
) -> Result<Arc<Controller>, String> {
    let lock = lock_workspace(&builder.home, &builder.workspace_path)?;
    let definitions = disk_definitions(builder)?;
    let id = random_id().map_err(|error| format!("create workflow runtime id: {error}"))?;
    let session = SharedSession::new(Arc::new(MemoryHandle::new(Header {
        version: CURRENT_VERSION,
        id,
        workspace: builder.workspace_path.clone(),
        profile: runtime.model_selector.to_string(),
        provider: runtime.provider_type.clone(),
        model: runtime.model.clone(),
        created_at: Utc::now(),
    })));
    let owner = Arc::new(
        builder
            .build_workflow_runner(&session, runtime, stderr)
            .await?,
    );
    let controller = finish_controller(builder, runtime, Arc::clone(&owner), definitions);
    if controller.is_err() {
        // A failed composition is tried again on the next workflow call, so
        // the runner built for it must not keep its session resources.
        owner.close();
        owner.session().close_resources().await;
    }
    let controller = controller?;
    let home = builder.home.clone();
    let workspace = builder.workspace_path.clone();
    controller.set_ownership(Box::new(lock), move || {
        lock_workspace(&home, &workspace).map(|lock| Box::new(lock) as Box<dyn Send>)
    });
    Ok(controller)
}

/// The controller over `owner`, the internal runner that executes steps.
fn finish_controller(
    builder: &Builder,
    runtime: &Runtime,
    owner: Arc<Runner>,
    definitions: DiskDefinitions,
) -> Result<Arc<Controller>, String> {
    let runner = owner
        .subagents()
        .ok_or_else(|| "workflow runtime requires enabled agents".to_string())?;
    let store = builder
        .storage
        .workflow(&Path::new(&builder.home).join(".otto/workflows.db"))?;
    store
        .recover(&builder.workspace_path)
        .map_err(|error| error.to_string())?;
    let agents = otto_core::config::resolve_agents(
        &builder.config,
        &builder.environment,
        &builder.workspace_path,
    )
    .map_err(|error| error.to_string())?;
    let controller = Controller::new_with_deadlines(
        store,
        definitions,
        Arc::new(AgentExecutor {
            owner,
            runner,
            workspace: builder.workspace_path.clone(),
            runtime: RuntimeIdentity {
                profile: runtime.model_selector.to_string(),
                provider: runtime.provider_name.clone(),
                model: runtime.model.clone(),
            },
            encrypted: builder
                .passphrase_transcripts()
                .then(|| builder.storage.shared_sessions()),
        }),
        builder.workspace_path.clone(),
        Path::new(&builder.home)
            .join(".otto")
            .join(crate::workflow::observer::SESSIONS_DIR),
        RuntimeIdentity {
            profile: runtime.model_selector.to_string(),
            provider: runtime.provider_name.clone(),
            model: runtime.model.clone(),
        },
        usize::try_from(agents.max_parallel).unwrap_or(1),
        DeadlinePolicy {
            step_timeout: runtime.resilience.deadlines.workflow_step_timeout,
            cancellation_grace: runtime.resilience.deadlines.cancellation_grace,
        },
        Arc::clone(&builder.logger),
        runtime.budget,
    );
    controller.attach_approvals(&builder.approvals)?;
    Ok(controller)
}

pub(super) fn disk_definitions(builder: &Builder) -> Result<DiskDefinitions, String> {
    let (_, roots, context) = agent_roots(builder)?;
    Ok(DiskDefinitions::new(
        workflow_roots(&builder.home, &builder.workspace_path),
        roots,
    )
    .with_agent_context(context))
}

/// The agents configuration and the `AGENT.md` roots of the internal
/// workflow runner: agents enabled even when conversational delegation is
/// off, with the same project-trust filtering as every catalog root.
pub(crate) fn agent_roots(
    builder: &Builder,
) -> Result<
    (
        AgentsRuntime,
        Vec<PathBuf>,
        crate::subagent::definition::DiscoveryContext,
    ),
    String,
> {
    let mut discovery = builder.config.clone();
    discovery.agents.enabled = Some(true);
    let agents = otto_core::config::resolve_agents(
        &discovery,
        &builder.environment,
        &builder.workspace_path,
    )
    .map_err(|error| error.to_string())?;
    let selection = crate::config::layered::catalog_selection(
        &discovery,
        Path::new(&builder.home),
        Path::new(&builder.workspace_path),
        &agents.roots,
        "agents",
    )?;
    Ok((
        agents,
        selection.roots.into_iter().map(PathBuf::from).collect(),
        crate::subagent::definition::DiscoveryContext {
            excluded_untrusted: selection.excluded_untrusted,
            disabled: false,
        },
    ))
}

/// Discover the current workspace's definitions without opening a workflow runtime.
pub fn discover_definitions(builder: &Builder) -> Result<Catalog, String> {
    Ok(disk_definitions(builder)?.discover())
}

fn workflow_roots(home: &str, workspace: &str) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(2);
    if !home.is_empty() {
        roots.push(Path::new(home).join(".otto/workflows"));
    }
    roots.push(Path::new(workspace).join(".otto/workflows"));
    roots
}

pub fn lock_workspace(home: &str, workspace: &str) -> Result<Flock<std::fs::File>, String> {
    use std::os::unix::fs::OpenOptionsExt;

    let directory = Path::new(home).join(".otto/workflow-locks");
    std::fs::create_dir_all(&directory).map_err(|_| "workflow runtime unavailable".to_string())?;
    std::fs::set_permissions(
        &directory,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .map_err(|_| "workflow runtime unavailable".to_string())?;
    let key = otto_session::workspace_key(Path::new(workspace))
        .map_err(|_| "workflow runtime unavailable".to_string())?;
    let path = directory.join(format!("{key}.lock"));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(|_| "workflow runtime unavailable".to_string())?;
    std::fs::set_permissions(
        path,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600),
    )
    .map_err(|_| "workflow runtime unavailable".to_string())?;
    Flock::lock(file, FlockArg::LockExclusiveNonblock)
        .map_err(|_| "workflow runtime is already active for this workspace".to_string())
}
