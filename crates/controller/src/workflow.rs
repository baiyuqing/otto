//! The workflow executor: runs the leaf steps of an `otto-workflow` run on
//! this controller's runner. `agent` steps start a sub-agent and wait for it;
//! `tool` steps call one registered tool through the runner's registry, so
//! the approval policy, the sandbox and argument checks apply unchanged.

use std::sync::Arc;
use std::time::Duration;

use otto_assembly::builder::Runner;
use otto_core::model::{EffectCertainty, OperationDisposition, RetrySafety};
use otto_workflow::driver::Executor;
use otto_workflow::engine::{Attempt, Outcome, Work};
use otto_workflow::store::Run;
use tokio_util::sync::CancellationToken;

// SECTION: executor

/// Finds the runner in force when a step starts: a controller rebuilds its
/// runner after a model or profile change, so it is not fixed at startup.
pub type RunnerSource = Arc<dyn Fn() -> Option<Arc<Runner>> + Send + Sync>;

/// Runs workflow steps on the current runner of a controller.
pub struct ControllerExecutor {
    source: RunnerSource,
}

impl ControllerExecutor {
    pub fn new(source: RunnerSource) -> Self {
        Self { source }
    }

    /// An executor over `controller`'s current runner.
    pub fn for_controller(controller: Arc<crate::Controller>) -> Self {
        Self::new(Arc::new(move || controller.current_runner()))
    }

    async fn run_agent(
        &self,
        run: &Run,
        attempt: &Attempt,
        agent: &str,
        model: &str,
        prompt: &str,
        cancel: &CancellationToken,
    ) -> Outcome {
        let Some(runner) = (self.source)() else {
            return Outcome::Errored {
                message: "the session is closed".into(),
                transient: true,
            };
        };
        let Some(subagents) = runner.subagents() else {
            return Outcome::Failed {
                message: "sub-agents are disabled in this session".into(),
            };
        };
        let request = otto_subagent::runner::StartRequest {
            prompt: format!(
                "{prompt}\n\n[workflow {} step {} attempt {}; idempotency key {}]",
                run.name, attempt.node, attempt.attempt, attempt.idempotency_key
            ),
            description: format!("workflow {} step {}", run.name, attempt.node),
            agent: agent.to_string(),
            model: model.to_string(),
            ..Default::default()
        };
        let task = match subagents.start(request).await {
            Ok(task) => task,
            Err(error) => {
                return Outcome::Failed {
                    message: error.to_string(),
                };
            }
        };
        match subagents.tasks().wait(&task.id, cancel).await {
            Ok(task) => task_outcome(&task),
            Err(_) => {
                let _ = subagents.tasks().cancel(&task.id);
                Outcome::Interrupted {
                    message: "the step was canceled while its agent ran".into(),
                }
            }
        }
    }
}

#[async_trait::async_trait]
impl Executor for ControllerExecutor {
    fn safety(&self, work: &Work) -> RetrySafety {
        let Some(runner) = (self.source)() else {
            return RetrySafety::NonIdempotent;
        };
        match work {
            Work::Tool { name, .. } => runner.tool_retry_safety(name),
            Work::Agent { agent, .. } => {
                let read_only = !agent.is_empty()
                    && runner.subagents().is_some_and(|subagents| {
                        subagents.catalog().lookup(agent).is_some_and(|definition| {
                            matches!(
                                definition.write_policy,
                                otto_subagent::definition::WritePolicy::ReadOnly
                                    | otto_subagent::definition::WritePolicy::ProposeOnly
                            )
                        })
                    });
                if read_only {
                    RetrySafety::ReadOnly
                } else {
                    RetrySafety::NonIdempotent
                }
            }
        }
    }

    async fn execute(&self, run: &Run, attempt: &Attempt, cancel: &CancellationToken) -> Outcome {
        match &attempt.work {
            Work::Agent {
                agent,
                model,
                prompt,
            } => {
                self.run_agent(run, attempt, agent, model, prompt, cancel)
                    .await
            }
            Work::Tool { name, arguments } => {
                let raw = match serde_json::value::to_raw_value(arguments) {
                    Ok(raw) => raw,
                    Err(error) => {
                        return Outcome::Failed {
                            message: format!("tool arguments: {error}"),
                        };
                    }
                };
                let timeout = attempt.timeout_ms.map(Duration::from_millis);
                let Some(runner) = (self.source)() else {
                    return Outcome::Errored {
                        message: "the session is closed".into(),
                        transient: true,
                    };
                };
                let call_id = format!("workflow:{}:{}#{}", run.id, attempt.node, attempt.attempt);
                match runner
                    .execute_tool(&call_id, name, &raw, timeout, cancel)
                    .await
                {
                    Ok((execution, _)) => tool_outcome(
                        &execution.result.content,
                        execution.result.is_error,
                        execution.outcome.disposition,
                        execution.outcome.effect_certainty,
                    ),
                    Err(message) => Outcome::Interrupted { message },
                }
            }
        }
    }
}

// SECTION: worker

/// Starts the background worker that drives this workspace's workflow runs
/// on `controller`. `None` when the run store is unavailable.
pub fn spawn_worker(
    controller: Arc<crate::Controller>,
    shutdown: CancellationToken,
) -> Option<tokio::task::JoinHandle<()>> {
    let builder = Arc::clone(controller.builder());
    let service = builder.workflow_service()?;
    let controller_for_notices = Arc::clone(&controller);
    let worker = otto_workflow::worker::Worker {
        service,
        executor: Arc::new(ControllerExecutor::for_controller(controller)),
        notifier: Arc::new(ControllerNotifier(Arc::downgrade(&controller_for_notices))),
        wake: Arc::clone(&builder.workflow_wake),
    };
    Some(tokio::spawn(worker.run(shutdown)))
}

/// Shows workflow gates and finished runs as notices of the session that
/// runs the worker: the TUI and REPL print them and ring the bell, `otto
/// serve` and ACP deliver them to clients that follow notices. A tool step
/// that needs approval creates a normal approval request in the same
/// session, which every frontend already presents.
pub struct ControllerNotifier(std::sync::Weak<crate::Controller>);

impl otto_workflow::driver::Notifier for ControllerNotifier {
    fn gate(&self, run: &Run, node: &str, prompt: &str) {
        if let Some(controller) = self.0.upgrade() {
            controller.push_workflow_notice(&gate_notice(run, node, prompt));
        }
    }

    fn finished(&self, run: &Run) {
        if let Some(controller) = self.0.upgrade() {
            controller.push_workflow_notice(&finished_notice(run));
        }
    }
}

pub(crate) fn gate_notice(run: &Run, node: &str, prompt: &str) -> String {
    format!(
        "[workflow] {} ({}) waits at step {node}: {prompt}\n\
         Answer with `otto workflow decide {} {node} approve` (or reject), \
         or ask the assistant to use workflow_decide.",
        run.name, run.id, run.id
    )
}

pub(crate) fn finished_notice(run: &Run) -> String {
    let mut text = format!(
        "[workflow] {} ({}) ended: {}",
        run.name,
        run.id,
        run.state.phase.as_str()
    );
    if !run.state.message.is_empty() {
        text.push_str(&format!(" - {}", run.state.message));
    }
    text
}

// SECTION: outcomes

/// Maps a finished sub-agent task to a step outcome.
fn task_outcome(task: &otto_subagent::tasks::Task) -> Outcome {
    use otto_subagent::tasks::TaskStatus;
    match task.status {
        TaskStatus::Succeeded => Outcome::Succeeded {
            result: task.result.clone(),
        },
        TaskStatus::Failed => Outcome::Failed {
            message: task.error.clone(),
        },
        // The agent may have acted before it stopped: never replay blindly.
        TaskStatus::Canceled | TaskStatus::Interrupted | TaskStatus::Unavailable => {
            Outcome::Interrupted {
                message: if task.error.is_empty() {
                    format!("the agent ended {}", task.status.as_str())
                } else {
                    task.error.clone()
                },
            }
        }
        TaskStatus::Queued | TaskStatus::Running => Outcome::Interrupted {
            message: "the agent did not reach a final status".into(),
        },
    }
}

/// Words in a tool error that mark a failure worth retrying.
const TRANSIENT_MARKERS: [&str; 10] = [
    "timed out",
    "timeout",
    "connection",
    "temporarily",
    "unavailable",
    "rate limit",
    "429",
    "502",
    "503",
    "504",
];

/// Maps one tool execution to a step outcome. A failure whose effect is
/// unknown becomes `Interrupted`, so recovery rules decide whether it may
/// run again; a failure that provably had no effect may be retried.
fn tool_outcome(
    content: &str,
    is_error: bool,
    disposition: OperationDisposition,
    certainty: EffectCertainty,
) -> Outcome {
    if !is_error && disposition == OperationDisposition::Succeeded {
        return Outcome::Succeeded {
            result: content.to_string(),
        };
    }
    let lower = content.to_ascii_lowercase();
    let transient = TRANSIENT_MARKERS.iter().any(|m| lower.contains(m));
    match (disposition, certainty) {
        (_, EffectCertainty::Unknown) => Outcome::Interrupted {
            message: content.to_string(),
        },
        (OperationDisposition::DeadlineExceeded, _) => Outcome::Errored {
            message: content.to_string(),
            transient: true,
        },
        (OperationDisposition::Interrupted | OperationDisposition::Cancelled, _) => {
            Outcome::Errored {
                message: content.to_string(),
                transient,
            }
        }
        _ if transient => Outcome::Errored {
            message: content.to_string(),
            transient: true,
        },
        _ => Outcome::Failed {
            message: content.to_string(),
        },
    }
}

#[cfg(test)]
mod tests;
