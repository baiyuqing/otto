//! Workflow definitions and durable run orchestration.
mod ownership;
#[cfg(test)]
use super::Store;
use super::contracts::*;
use super::error::Error;
use super::repository::WorkflowStore;
use otto_platform::deadline::{Control, Deadline};
use otto_platform::log::Logger;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
const MAX_DEFINITION_BYTES: usize = 1 << 20;
const MAX_DESCRIPTION_CHARS: usize = 1024;
const MAX_STEPS: usize = 32;

#[async_trait::async_trait]
pub trait Executor: Send + Sync {
    async fn execute(&self, attempt: Attempt, control: &Control) -> Result<String, String>;

    /// The file-name suffix of the step transcripts `execute` writes; the
    /// attempt's `transcript_path` ends with it.
    fn transcript_suffix(&self) -> &'static str {
        otto_session::PLAINTEXT_TRANSCRIPT_SUFFIX
    }

    async fn close(&self) {}
}

struct ActiveRun {
    cancel: CancellationToken,
    done: watch::Receiver<DriverPhase>,
    relaunch_requested: bool,
}

/// How a conversational `workflow_start` was admitted.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StartAdmission<'a> {
    /// The approval named the definition with this hash. A run is created
    /// only from a definition read at the start with the same hash.
    Approved { definition_hash: &'a str },
    /// No approval was requested because the definition was not discovered
    /// when the call was admitted. Only the run of an earlier attempt of the
    /// same operation is returned; no run is created.
    ReceiptOnly,
}

/// Whether the driver task of one launch is still running. Every waiter holds
/// a receiver, so a waiter that subscribes before the driver finishes observes
/// `Finished`; a waiter that subscribes later finds no active run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriverPhase {
    Driving,
    Finished,
}

/// Returns when the driver behind `done` has finished. A dropped sender means
/// the driver task is gone, which is the same outcome.
async fn driver_finished(mut done: watch::Receiver<DriverPhase>) {
    let _ = done.wait_for(|phase| *phase == DriverPhase::Finished).await;
}

#[async_trait::async_trait]
pub(crate) trait Delivery: Send + Sync {
    fn stop(&self);
    fn is_stopped(&self) -> bool;
    async fn join(&self);
}

pub struct Controller {
    deliveries: Mutex<Option<Vec<Arc<dyn Delivery>>>>,
    pub(crate) approval_service: Mutex<Option<std::sync::Weak<crate::approval::Service>>>,
    pub(crate) store: Arc<dyn WorkflowStore>,
    /// Read at every start, list and inspect; a run keeps the definition it
    /// stored at its start.
    definitions: Box<dyn DefinitionSource>,
    executor: Arc<dyn Executor>,
    pub(crate) workspace: String,
    transcript_root: PathBuf,
    runtime: RuntimeIdentity,
    semaphore: Arc<Semaphore>,
    deadlines: DeadlinePolicy,
    logger: Arc<Logger>,
    active: Mutex<HashMap<String, ActiveRun>>,
    guard: Mutex<ownership::Ownership>,
    /// The policy of a root this controller starts for a run that no parent
    /// turn started.
    budget_policy: otto_core::agent::budget::BudgetPolicy,
    /// The root budget of each run that has not ended, by run id: the root
    /// of the parent turn that started it, or a root of its own. In memory
    /// only, so a run recovered by a new process gets a new root.
    budgets: Mutex<HashMap<String, otto_core::agent::budget::RootBudget>>,
    /// The number of [`Controller::register_delivery`] calls, so a test can
    /// check that a session binds its notices once.
    #[cfg(test)]
    pub(crate) delivery_registrations: std::sync::atomic::AtomicUsize,
}

impl Controller {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Arc<dyn WorkflowStore>,
        definitions: impl DefinitionSource + 'static,
        executor: Arc<dyn Executor>,
        workspace: String,
        transcript_root: PathBuf,
        runtime: RuntimeIdentity,
        max_parallel: usize,
    ) -> Arc<Self> {
        // Tests that have no process log write no events.
        Self::new_with_deadlines(
            store,
            definitions,
            executor,
            workspace,
            transcript_root,
            runtime,
            max_parallel,
            DeadlinePolicy::default(),
            Arc::new(Logger::discard()),
            otto_core::agent::budget::BudgetPolicy::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_deadlines(
        store: Arc<dyn WorkflowStore>,
        definitions: impl DefinitionSource + 'static,
        executor: Arc<dyn Executor>,
        workspace: String,
        transcript_root: PathBuf,
        runtime: RuntimeIdentity,
        max_parallel: usize,
        deadlines: DeadlinePolicy,
        logger: Arc<Logger>,
        budget_policy: otto_core::agent::budget::BudgetPolicy,
    ) -> Arc<Self> {
        Arc::new(Self {
            deliveries: Mutex::new(Some(Vec::new())),
            approval_service: Mutex::new(None),
            store,
            definitions: Box::new(definitions),
            executor,
            workspace,
            transcript_root,
            runtime,
            semaphore: Arc::new(Semaphore::new(max_parallel.max(1))),
            deadlines,
            logger,
            active: Mutex::new(HashMap::new()),
            guard: Mutex::new(ownership::Ownership::default()),
            budget_policy,
            budgets: Mutex::new(HashMap::new()),
            #[cfg(test)]
            delivery_registrations: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// The catalog read at this call, including invalid-definition
    /// diagnostics.
    pub fn catalog(&self) -> Catalog {
        self.definitions.discover()
    }

    /// The named definition as read at this call.
    pub fn inspect(&self, name: &str) -> Result<Definition, Error> {
        self.catalog().lookup(name).cloned().ok_or_else(|| {
            Error::not_found("workflow not found; use workflow_list to see the discovered definitions and diagnostics")
        })
    }

    /// The catalog a start validates against. Its diagnostics go to the
    /// process log once per start.
    fn start_catalog(&self) -> Catalog {
        let catalog = self.catalog();
        for warning in catalog.diagnostics() {
            self.logger.warn(
                "workflow_definition_warning",
                &[("warning", warning.clone())],
            );
        }
        catalog
    }

    pub async fn start(self: &Arc<Self>, workflow: &str, input: &str) -> Result<Run, Error> {
        let _operation = self.operation()?;
        super::provenance::admit_start()?;
        let catalog = self.start_catalog();
        let definition = catalog
            .lookup(workflow)
            .ok_or_else(|| Error::not_found(format!("workflow {workflow:?} not found")))?;
        validate_write_coordination(definition)?;
        validate_prompt_budget(definition, input)?;
        let id = random_id().map_err(|_| Error::internal("generate workflow id failed"))?;
        let run = self.store.create_run(
            &id,
            definition,
            &self.workspace,
            &self.runtime.profile,
            &self.runtime.provider,
            &self.runtime.model,
            input,
        )?;
        self.launch(id)?;
        Ok(run)
    }

    /// Admits only a trusted parent binding; the workflow executor has no binding.
    /// The run of an earlier attempt of the same operation is returned first;
    /// otherwise `admission` decides whether a run is created.
    pub(crate) async fn start_parent(
        self: &Arc<Self>,
        workflow: &str,
        input: &str,
        session: &str,
        operation: &str,
        budget: otto_core::agent::budget::RootBudget,
        admission: StartAdmission<'_>,
    ) -> Result<Run, Error> {
        super::provenance::admit_start()?;
        let _ownership = self.operation()?;
        if let Some(run) = self.store.origin_run(&self.workspace, session, operation)? {
            if run.workflow != workflow || run.input != input {
                return Err(Error::conflict(
                    "operation receipt conflicts with workflow/input; inspect original run instead of replaying",
                ));
            }
            return Ok(run);
        }
        let StartAdmission::Approved { definition_hash } = admission else {
            return Err(Error::not_found(format!(
                "workflow {workflow:?} was not discovered when this call was admitted; use workflow_list, then call workflow_start again"
            )));
        };
        let catalog = self.start_catalog();
        let definition = catalog
            .lookup(workflow)
            .ok_or_else(|| Error::not_found("workflow not found; use workflow_list"))?;
        if definition.hash != definition_hash {
            return Err(Error::conflict(
                "workflow definition changed after approval; call workflow_start again to approve the current definition",
            ));
        }
        validate_write_coordination(definition)?;
        validate_prompt_budget(definition, input)?;
        let id = random_id().map_err(|_| Error::internal("generate workflow id failed"))?;
        let (run, created) = self.store.create_origin_run(
            &id,
            definition,
            &self.workspace,
            &self.runtime,
            input,
            session,
            operation,
        )?;
        // Reconciliation must never relaunch an existing run after uncertain effects.
        if created {
            self.set_budget(&run.id, budget);
            self.launch(run.id.clone())?;
        }
        Ok(run)
    }

    pub fn get(&self, run_id: &str) -> Result<Run, Error> {
        let run = self
            .store
            .get_run(run_id)?
            .ok_or_else(|| Error::not_found("workflow run not found"))?;
        if run.workspace != self.workspace {
            return Err(Error::not_found("workflow run not found"));
        }
        Ok(run)
    }

    pub fn list(&self) -> Result<Vec<Run>, Error> {
        self.store.list_runs(&self.workspace, &ListQuery::all())
    }

    /// One bounded page of runs, newest first, with the cursor for the next
    /// page when more remain.
    pub fn page(&self, limit: usize, before: Option<String>) -> Result<RunPage, Error> {
        let limit = limit.clamp(1, MAX_PAGE_LIMIT);
        let mut runs = self
            .store
            .list_runs(&self.workspace, &ListQuery::page(limit + 1, before))?;
        let next_before = if runs.len() > limit {
            runs.truncate(limit);
            runs.last()
                .map(|run| run.created_at.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        Ok(RunPage { runs, next_before })
    }

    pub fn requests(&self, run_id: &str) -> Result<Vec<ApprovalRequest>, Error> {
        self.get(run_id)?;
        self.store.requests(run_id)
    }

    pub fn events(&self, run_id: &str, after: i64) -> Result<Vec<EventRecord>, Error> {
        self.get(run_id)?;
        self.store.events(run_id, after)
    }

    /// Returns the run once no driver owns it, following relaunches, or as
    /// soon as its status needs an external action: paused, waiting or final.
    /// A canceling run is still owned by the driver whose attempts end it.
    pub async fn wait(&self, run_id: &str) -> Result<Run, Error> {
        loop {
            let run = self.get(run_id)?;
            if !matches!(run.status, RunStatus::Running | RunStatus::Canceling) {
                return Ok(run);
            }
            let done = self
                .active
                .lock()
                .map_err(|_| runtime_unavailable())?
                .get(run_id)
                .map(|active| active.done.clone());
            let Some(done) = done else {
                return Ok(run);
            };
            driver_finished(done.clone()).await;
            if self.forget_finished_driver(run_id, &done)? {
                return self.get(run_id);
            }
        }
    }

    /// Removes the run's active entry when it still holds `done` after that
    /// driver finished. A driver task removes its own entry before it reports
    /// `Finished`, so only a task that ended without that cleanup (a panic,
    /// which drops the sender) leaves it; a waiter would otherwise find the same
    /// finished entry on every iteration.
    fn forget_finished_driver(
        &self,
        run_id: &str,
        done: &watch::Receiver<DriverPhase>,
    ) -> Result<bool, Error> {
        let mut active = self.active.lock().map_err(|_| runtime_unavailable())?;
        if active
            .get(run_id)
            .is_some_and(|entry| entry.done.same_channel(done))
        {
            active.remove(run_id);
            return Ok(true);
        }
        Ok(false)
    }

    pub async fn resume(
        self: &Arc<Self>,
        run_id: &str,
        retry_step: Option<&str>,
    ) -> Result<Run, Error> {
        super::provenance::admit_start()?;
        let _operation = self.operation()?;
        let run = self.get(run_id)?;
        if run.profile != self.runtime.profile
            || run.provider != self.runtime.provider
            || run.model != self.runtime.model
        {
            return Err(Error::conflict(
                "workflow runtime no longer matches the stored run",
            ));
        }
        if let Some(step_id) = retry_step {
            self.store.retry(run_id, step_id)?;
            // An explicit retry starts a new root: the run's earlier root may
            // be the one that ran out.
            self.forget_budget(run_id);
        } else {
            self.store.resume(run_id)?;
        }
        let current = self.get(run_id)?;
        if current.status == RunStatus::Running {
            self.launch(run_id.to_string())?;
        }
        Ok(current)
    }

    pub async fn fork(self: &Arc<Self>, run_id: &str, after_step: &str) -> Result<Run, Error> {
        super::provenance::admit_start()?;
        let _operation = self.operation()?;
        let source = self.get(run_id)?;
        if source.profile != self.runtime.profile
            || source.provider != self.runtime.provider
            || source.model != self.runtime.model
        {
            return Err(Error::conflict(
                "workflow runtime no longer matches the stored run",
            ));
        }
        validate_prompt_budget(&source.definition, &source.input)?;
        let id = random_id().map_err(|_| Error::internal("generate workflow id failed"))?;
        let fork = self.store.fork_run(&id, run_id, after_step)?;
        if fork.status == RunStatus::Running {
            self.launch(id)?;
        }
        Ok(fork)
    }

    /// Cancels a run the way a rejected gate does: the store first records
    /// the cancellation (`canceling` while an attempt runs, else `canceled`),
    /// then the run's driver is stopped and awaited, and it records each
    /// stopped attempt as canceled, which makes a canceling run `canceled`.
    /// Returns after the driver finished.
    pub async fn cancel(&self, run_id: &str) -> Result<Run, Error> {
        let _operation = self.operation()?;
        self.get(run_id)?;
        let transition = self.store.cancel_run(run_id)?;
        self.retire_stale_gates(run_id);
        self.stop_driver(run_id).await?;
        self.log_if_ended(run_id, transition);
        self.get(run_id)
    }

    /// Cancels the run's driver and waits until it has finished. A driver
    /// that relaunched itself before it saw the cancellation is stopped too,
    /// so no driver owns the run when this returns.
    async fn stop_driver(&self, run_id: &str) -> Result<(), Error> {
        loop {
            let active = self
                .active
                .lock()
                .map_err(|_| runtime_unavailable())?
                .get(run_id)
                .map(|active| (active.cancel.clone(), active.done.clone()));
            let Some((cancel, done)) = active else {
                return Ok(());
            };
            cancel.cancel();
            driver_finished(done.clone()).await;
            self.forget_finished_driver(run_id, &done)?;
        }
    }

    fn set_budget(&self, run_id: &str, budget: otto_core::agent::budget::RootBudget) {
        self.budgets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(run_id.to_string(), budget);
    }

    fn forget_budget(&self, run_id: &str) {
        self.budgets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(run_id);
    }

    /// The root every attempt of `run_id` charges: the one its parent turn
    /// handed over, or a new root under this controller's policy for a run
    /// that was started without one (a command, a restart, a retry).
    fn run_budget(&self, run_id: &str) -> otto_core::agent::budget::RootBudget {
        self.budgets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .entry(run_id.to_string())
            .or_insert_with(|| {
                otto_core::agent::budget::RootBudget::new(
                    crate::subagent::new_budget_id(),
                    self.budget_policy,
                    otto_platform::clock::process_clock(),
                )
            })
            .clone()
    }

    /// Writes `workflow_run_finished` when `transition` ended the run. Every
    /// caller of a store transaction that can end a run calls this with the
    /// transaction's result, so the event is written once per run end.
    pub(super) fn log_if_ended(&self, run_id: &str, transition: RunTransition) {
        if !transition.ended() {
            return;
        }
        let Ok(run) = self.get(run_id) else {
            return;
        };
        let mut fields = vec![
            ("run_id", run.id.clone()),
            ("workflow", run.workflow.clone()),
            ("status", transition.after.as_str().to_string()),
        ];
        if let Some(duration) = self.store.run_age_ms(&run.id) {
            fields.push(("duration_ms", duration.to_string()));
        }
        self.logger.info("workflow_run_finished", &fields);
    }

    fn log_step_finished(&self, run: &Run, step_id: &str, status: &str, started: Instant) {
        self.logger.info(
            "workflow_step_finished",
            &[
                ("run_id", run.id.clone()),
                ("workflow", run.workflow.clone()),
                ("step_id", step_id.to_string()),
                ("status", status.to_string()),
                ("duration_ms", started.elapsed().as_millis().to_string()),
            ],
        );
    }

    /// The number of runs currently executing. Used by `otto_app::serve`'s
    /// workspace removal to refuse unloading a workspace with work in
    /// flight.
    pub fn active_runs(&self) -> usize {
        self.active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len()
    }

    pub(crate) fn register_delivery(&self, binding: Arc<dyn Delivery>) {
        #[cfg(test)]
        self.delivery_registrations
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut deliveries = self.deliveries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(deliveries) = deliveries.as_mut() {
            // A closed runner stops its binding; drop it so the list stays bounded.
            deliveries.retain(|registered| !registered.is_stopped());
            deliveries.push(binding);
        } else {
            binding.stop();
        }
    }
    pub async fn close(&self) {
        let _operation = self.operation().ok();
        self.finish_close();
        let deliveries = self
            .deliveries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .unwrap_or_default();
        for binding in &deliveries {
            binding.stop();
        }
        for binding in deliveries {
            binding.join().await;
        }
        let run_ids: Vec<String> = self
            .active
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .keys()
            .cloned()
            .collect();
        for run_id in &run_ids {
            if let Some(active) = self
                .active
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .get(run_id)
            {
                active.cancel.cancel();
            }
        }
        for run_id in run_ids {
            let _ = self.stop_driver(&run_id).await;
            if let Ok(transition) = self.store.pause_run(&run_id, "workflow runtime closed") {
                self.log_if_ended(&run_id, transition);
            }
        }
        self.executor.close().await;
    }

    fn launch(self: &Arc<Self>, run_id: String) -> Result<(), Error> {
        let cancel = CancellationToken::new();
        let (finished, done) = watch::channel(DriverPhase::Driving);
        {
            let mut active = self.active.lock().map_err(|_| runtime_unavailable())?;
            if let Some(active) = active.get_mut(&run_id) {
                active.relaunch_requested = true;
                return Ok(());
            }
            active.insert(
                run_id.clone(),
                ActiveRun {
                    cancel: cancel.clone(),
                    done,
                    relaunch_requested: false,
                },
            );
        }
        // Pin ownership before the task can be first polled.
        self.guard
            .lock()
            .map_err(|_| runtime_unavailable())?
            .operations += 1;
        let controller = Arc::clone(self);
        tokio::spawn(async move {
            let _operation = ownership::Operation(&controller);
            if let Err(error) = controller.drive(&run_id, &cancel).await {
                // The cause goes to the log and onto the attempts the pause
                // interrupts. The pause settles the run with no owner, so the
                // run may now be paused, waiting, canceling or final.
                let reason = error.to_string();
                let status = match controller.store.pause_run(&run_id, &reason) {
                    Ok(transition) => {
                        controller.log_if_ended(&run_id, transition);
                        transition.after.as_str()
                    }
                    Err(_) => "unknown",
                };
                controller.logger.error(
                    "workflow_driver_error",
                    &[
                        ("run_id", run_id.clone()),
                        ("reason", reason),
                        ("status", status.to_string()),
                    ],
                );
            }
            let active = controller
                .active
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .remove(&run_id);
            let relaunch = !cancel.is_cancelled()
                && (active.is_some_and(|active| active.relaunch_requested)
                    || controller.get(&run_id).is_ok_and(|run| {
                        run.status == RunStatus::Running
                            && run
                                .steps
                                .iter()
                                .any(|step| step.status == StepStatus::Ready)
                    }));
            if relaunch {
                let _ = controller.launch(run_id.clone());
            }
            if controller
                .get(&run_id)
                .is_ok_and(|run| run.status.is_final())
            {
                controller.forget_budget(&run_id);
            }
            drop(_operation);
            finished.send_replace(DriverPhase::Finished);
        });
        Ok(())
    }
}

/// The step prompt, the run input and the handoff line: the part of an attempt
/// prompt that predecessor results cannot shrink. Fails when it alone exceeds
/// the prompt budget.
fn base_prompt(
    step_prompt: &str,
    kind: StepKind,
    needs: &[String],
    input: &str,
) -> Result<String, Error> {
    let mut prompt = step_prompt.to_string();
    if !input.is_empty() {
        prompt.push_str("\n\n## Workflow input\n");
        prompt.push_str(input);
    }
    if kind == StepKind::Handoff {
        prompt.push_str("\n\n## Handoff\nYou are receiving control from: ");
        prompt.push_str(&needs.join(", "));
    }
    if prompt.len() > MAX_TEXT_BYTES {
        return Err(Error::invalid(
            "workflow step prompt and input exceed 65536 UTF-8 bytes",
        ));
    }
    Ok(prompt)
}

/// Rejects a run whose step prompt and input cannot fit one attempt prompt,
/// before the run is stored.
fn validate_prompt_budget(definition: &Definition, input: &str) -> Result<(), Error> {
    for step in definition
        .steps
        .iter()
        .filter(|step| step.kind != StepKind::Approval)
    {
        base_prompt(&step.prompt, step.kind, &step.needs, input).map_err(|_| {
            Error::invalid(format!(
                "workflow input and the prompt of step {:?} exceed 65536 UTF-8 bytes",
                step.id
            ))
        })?;
    }
    Ok(())
}

/// Assembles one attempt prompt. Dependency results share whatever budget the
/// step prompt and workflow input leave, so a large upstream result truncates
/// with a marker instead of failing after the attempt is already claimed.
fn attempt_prompt(run: &Run, step: &StepRecord) -> Result<String, Error> {
    let mut prompt = base_prompt(&step.prompt, step.kind, &step.needs, &run.input)?;
    for (index, dependency) in step.needs.iter().enumerate() {
        let result = run
            .steps
            .iter()
            .find(|candidate| &candidate.id == dependency)
            .filter(|candidate| candidate.status == StepStatus::Succeeded)
            .map(|candidate| candidate.result.as_str())
            .ok_or_else(|| {
                Error::conflict(format!("workflow dependency {dependency:?} has no result"))
            })?;
        prompt.push_str("\n\n## Result from ");
        prompt.push_str(dependency);
        prompt.push('\n');
        // Split what is left evenly over the dependencies still to come.
        let budget = MAX_TEXT_BYTES.saturating_sub(prompt.len()) / (step.needs.len() - index);
        prompt.push_str(&excerpt(result, budget));
    }
    Ok(prompt)
}

/// Returns at most `budget` bytes of `result`, marking a cut when it happens.
fn excerpt(result: &str, budget: usize) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    const MARKER: &str = "\n[truncated]";
    if result.len() <= budget {
        return Cow::Borrowed(result);
    }
    let keep = if budget > MARKER.len() {
        budget - MARKER.len()
    } else {
        budget
    };
    let mut end = keep.min(result.len());
    while end > 0 && !result.is_char_boundary(end) {
        end -= 1;
    }
    let mut text = String::with_capacity(end + MARKER.len());
    text.push_str(&result[..end]);
    if budget > MARKER.len() {
        text.push_str(MARKER);
    }
    Cow::Owned(text)
}

fn runtime_unavailable() -> Error {
    Error::unavailable("workflow runtime unavailable")
}

fn random_id() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn secure_directory(path: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(path)
        .map_err(|_| Error::unavailable("create workflow transcript directory failed"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|_| Error::unavailable("secure workflow transcript directory failed"))
}

mod definition;
mod drive;
mod gates;

use gates::approval_failure;

pub use definition::*;

#[cfg(test)]
mod tests;
