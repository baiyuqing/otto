//! The model tools: `workflow_submit`, `workflow_list`, `workflow_get`,
//! `workflow_decide` and `workflow_stop`. They call the [`Service`]; the
//! [`crate::worker::Worker`] drives submitted runs in the background.

use std::collections::BTreeMap;
use std::sync::Arc;

use otto_core::model::{RetrySafety, ToolDefinition};
use otto_core::tool::ToolResult;
use serde::Deserialize;
use serde_json::json;
use serde_json::value::RawValue;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::driver::{Service, Submit};
use crate::engine::{Decision, RunPhase};
use crate::store::{Error, Run};
use crate::validate::Bundle;
use otto_tool::result::decode_strict_json;
use otto_tool::{ApprovalSpec, Tool, definition, error_result, preflight_error, text_result};

// SECTION: context

/// Everything the workflow tools of one session share.
#[derive(Clone)]
pub struct Context {
    /// `None` when `~/.otto/workflow-runs.db` could not be opened.
    pub service: Option<Arc<Service>>,
    /// The workspace root, for resolving `file` and `templateRef` names.
    pub workspace: String,
    /// Rung when a run is submitted, decided or stopped, so the worker
    /// picks it up without waiting for its poll.
    pub wake: Arc<Notify>,
}

const NO_STORE: &str = "workflows are unavailable: ~/.otto/workflow-runs.db could not be opened";

impl Context {
    fn service(&self) -> Result<&Arc<Service>, ToolResult> {
        self.service
            .as_ref()
            .ok_or_else(|| preflight_error(NO_STORE))
    }
}

/// The five workflow tools.
pub fn tools(context: &Context) -> Vec<Box<dyn Tool + Send + Sync>> {
    vec![
        Box::new(SubmitTool(context.clone())),
        Box::new(ListTool(context.clone())),
        Box::new(GetTool(context.clone())),
        Box::new(DecideTool(context.clone())),
        Box::new(StopTool(context.clone())),
    ]
}

pub const SUBMIT_RETRY: (&str, RetrySafety) = ("workflow_submit", RetrySafety::IdempotentWithKey);
pub const LIST_RETRY: (&str, RetrySafety) = ("workflow_list", RetrySafety::ReadOnly);
pub const GET_RETRY: (&str, RetrySafety) = ("workflow_get", RetrySafety::ReadOnly);
pub const DECIDE_RETRY: (&str, RetrySafety) = ("workflow_decide", RetrySafety::Idempotent);
pub const STOP_RETRY: (&str, RetrySafety) = ("workflow_stop", RetrySafety::Idempotent);

fn store_error(error: Error) -> ToolResult {
    match error {
        Error::NotFound => preflight_error("No workflow run with that id in this workspace."),
        Error::Conflict(why) => preflight_error(format!("Rejected: {why}")),
        Error::Owned => preflight_error(error.to_string()),
        Error::Storage(_) => error_result(error.to_string()),
    }
}

// SECTION: submit

const SUBMIT_DESCRIPTION: &str = "Submit a durable workflow run defined in Argo Workflows style YAML \
(apiVersion otto.dev/v1alpha1). Give exactly one of `name` (a definition in \
<workspace>/.otto/workflows/<name>.yaml) or `yaml` (the definition text). `templateRef`s resolve \
to WorkflowTemplate files in the same directory. Pass `idempotency_key` to make retries safe: the \
same key and request return the original run, a different request with that key is rejected. \
Returns the run id and status; the run continues in the background.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitArgs {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    yaml: Option<String>,
    #[serde(default)]
    parameters: BTreeMap<String, String>,
    #[serde(default)]
    idempotency_key: Option<String>,
}

struct SubmitTool(Context);

impl SubmitTool {
    fn bundle(&self, args: &SubmitArgs) -> Result<Bundle, ToolResult> {
        let loaded = match (&args.name, &args.yaml) {
            (Some(name), None) => crate::catalog::load_named(&self.0.workspace, name),
            (None, Some(yaml)) => crate::catalog::load_text(&self.0.workspace, yaml),
            _ => return Err(preflight_error("Give exactly one of `name` or `yaml`.")),
        };
        loaded.map_err(preflight_error)
    }
}

#[async_trait::async_trait]
impl Tool for SubmitTool {
    fn definition(&self) -> ToolDefinition {
        definition(
            SUBMIT_RETRY.0,
            SUBMIT_DESCRIPTION,
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "name": {"type": "string", "description": "Definition file name without .yaml."},
                    "yaml": {"type": "string", "description": "The Workflow YAML text."},
                    "parameters": {
                        "type": "object",
                        "additionalProperties": {"type": "string"},
                        "description": "Values for spec.arguments.parameters."
                    },
                    "idempotency_key": {"type": "string", "description": "Up to 256 bytes; makes a repeated submit return the same run."}
                }
            }),
        )
    }

    fn retry_safety(&self) -> RetrySafety {
        SUBMIT_RETRY.1
    }

    /// A run executes agents and tools without the user present, so
    /// submitting one needs consent; each step's own tool calls still go
    /// through the approval policy when they run.
    fn approval_spec(&self, arguments: &RawValue) -> Result<Option<ApprovalSpec>, ToolResult> {
        let Ok(args) = decode_strict_json::<SubmitArgs>(arguments.get(), &[]) else {
            return Ok(None);
        };
        let Ok(bundle) = self.bundle(&args) else {
            return Ok(None);
        };
        let details = summarize_definition(&bundle);
        Ok(Some(ApprovalSpec {
            version: otto_approval::digest(&format!("{details}{:?}", args.parameters)),
            source: "workflow".into(),
            authority: otto_core::approval::Authority::Consent,
            title: format!("Run workflow {}?", bundle.document.metadata.name),
            reason: "A workflow runs agent and tool steps in the background.".into(),
            details,
            persistent: false,
        }))
    }

    async fn execute(&self, arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        let args = match decode_strict_json::<SubmitArgs>(arguments.get(), &[]) {
            Ok(args) => args,
            Err(message) => return preflight_error(message),
        };
        let service = match self.0.service() {
            Ok(service) => service,
            Err(result) => return result,
        };
        let bundle = match self.bundle(&args) {
            Ok(bundle) => bundle,
            Err(result) => return result,
        };
        match service.submit(Submit {
            bundle,
            parameters: args.parameters,
            idempotency_key: args.idempotency_key.unwrap_or_default(),
        }) {
            Ok(submitted) => {
                self.0.wake.notify_one();
                let prefix = match &submitted {
                    crate::store::Submitted::Created(_) => "Submitted",
                    crate::store::Submitted::Existing(_) => "Already submitted with this key",
                };
                text_result(format!("{prefix}.\n{}", format_run(submitted.run(), false)))
            }
            Err(error) => store_error(error),
        }
    }
}

/// The templates and leaf work of a definition, for an approval prompt.
fn summarize_definition(bundle: &Bundle) -> String {
    let mut lines = vec![format!(
        "workflow {} (entrypoint {})",
        bundle.document.metadata.name, bundle.document.spec.entrypoint
    )];
    let documents = std::iter::once(&bundle.document).chain(bundle.refs.values());
    for document in documents {
        for template in &document.spec.templates {
            let what = if let Some(agent) = &template.agent {
                format!(
                    "agent {}",
                    if agent.name.is_empty() {
                        "(default)"
                    } else {
                        &agent.name
                    }
                )
            } else if let Some(tool) = &template.tool {
                format!("tool {}", tool.name)
            } else if template.suspend.is_some() {
                "approval gate".to_string()
            } else {
                continue;
            };
            lines.push(format!(
                "- {}/{}: {what}",
                document.metadata.name, template.name
            ));
        }
    }
    lines.join("\n")
}

// SECTION: read

const LIST_DESCRIPTION: &str = "List this workspace's workflow runs, newest first: id, name, \
status and revision. Use workflow_get for one run's steps.";
const GET_DESCRIPTION: &str = "Show one workflow run: status, revision, and every step with its \
phase, attempts and message. Steps waiting for a decision are marked; answer them with \
workflow_decide.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetArgs {
    run_id: String,
}

struct ListTool(Context);
struct GetTool(Context);

#[async_trait::async_trait]
impl Tool for ListTool {
    fn definition(&self) -> ToolDefinition {
        definition(
            LIST_RETRY.0,
            LIST_DESCRIPTION,
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 100}}
            }),
        )
    }

    fn retry_safety(&self) -> RetrySafety {
        LIST_RETRY.1
    }

    async fn execute(&self, arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        let args = match decode_strict_json::<ListArgs>(arguments.get(), &[]) {
            Ok(args) => args,
            Err(message) => return preflight_error(message),
        };
        let service = match self.0.service() {
            Ok(service) => service,
            Err(result) => return result,
        };
        match service.list(args.limit.unwrap_or(20).clamp(1, 100)) {
            Ok(runs) if runs.is_empty() => text_result("No workflow runs in this workspace."),
            Ok(runs) => text_result(
                runs.iter()
                    .map(|run| format_run(run, false))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            Err(error) => store_error(error),
        }
    }
}

#[async_trait::async_trait]
impl Tool for GetTool {
    fn definition(&self) -> ToolDefinition {
        definition(
            GET_RETRY.0,
            GET_DESCRIPTION,
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["run_id"],
                "properties": {"run_id": {"type": "string"}}
            }),
        )
    }

    fn retry_safety(&self) -> RetrySafety {
        GET_RETRY.1
    }

    async fn execute(&self, arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        let args = match decode_strict_json::<GetArgs>(arguments.get(), &["run_id"]) {
            Ok(args) => args,
            Err(message) => return preflight_error(message),
        };
        let service = match self.0.service() {
            Ok(service) => service,
            Err(result) => return result,
        };
        match service.get(&args.run_id) {
            Ok(run) => text_result(format_run(&run, true)),
            Err(error) => store_error(error),
        }
    }
}

// SECTION: control

const DECIDE_DESCRIPTION: &str = "Answer a workflow step that waits for a decision: `approve` or \
`reject` a suspend gate; `retry`, `skip` or `fail` an interrupted step whose effect is unknown. \
Repeating the same decision is a no-op; a conflicting one is rejected. Pass `expected_revision` \
from workflow_get to refuse acting on a run that changed meanwhile.";
const STOP_DESCRIPTION: &str = "Stop a workflow run: running steps are canceled and nothing new \
starts. Stopping a stopped run is a no-op.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideArgs {
    run_id: String,
    step: String,
    decision: String,
    #[serde(default)]
    expected_revision: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopArgs {
    run_id: String,
    #[serde(default)]
    expected_revision: Option<i64>,
}

/// Parses a decision word.
pub fn parse_decision(word: &str) -> Option<Decision> {
    Some(match word {
        "approve" => Decision::Approve,
        "reject" => Decision::Reject,
        "retry" => Decision::Retry,
        "skip" => Decision::Skip,
        "fail" => Decision::Fail,
        _ => return None,
    })
}

struct DecideTool(Context);
struct StopTool(Context);

#[async_trait::async_trait]
impl Tool for DecideTool {
    fn definition(&self) -> ToolDefinition {
        definition(
            DECIDE_RETRY.0,
            DECIDE_DESCRIPTION,
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["run_id", "step", "decision"],
                "properties": {
                    "run_id": {"type": "string"},
                    "step": {"type": "string", "description": "The step id from workflow_get, such as main.approve."},
                    "decision": {"type": "string", "enum": ["approve", "reject", "retry", "skip", "fail"]},
                    "expected_revision": {"type": "integer"}
                }
            }),
        )
    }

    fn retry_safety(&self) -> RetrySafety {
        DECIDE_RETRY.1
    }

    /// A decision is a human checkpoint: it always waits for the user.
    fn approval_spec(&self, arguments: &RawValue) -> Result<Option<ApprovalSpec>, ToolResult> {
        let Ok(args) = decode_strict_json::<DecideArgs>(arguments.get(), &[]) else {
            return Ok(None);
        };
        let details = format!("run {} step {}: {}", args.run_id, args.step, args.decision);
        Ok(Some(ApprovalSpec {
            version: otto_approval::digest(&details),
            source: "workflow".into(),
            authority: otto_core::approval::Authority::Consent,
            title: format!("{} workflow step {}?", args.decision, args.step),
            reason: "Workflow decisions are made by a person.".into(),
            details,
            persistent: false,
        }))
    }

    async fn execute(&self, arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        let args = match decode_strict_json::<DecideArgs>(
            arguments.get(),
            &["run_id", "step", "decision"],
        ) {
            Ok(args) => args,
            Err(message) => return preflight_error(message),
        };
        let Some(decision) = parse_decision(&args.decision) else {
            return preflight_error("decision must be approve, reject, retry, skip or fail");
        };
        let service = match self.0.service() {
            Ok(service) => service,
            Err(result) => return result,
        };
        match service.decide(&args.run_id, &args.step, decision, args.expected_revision) {
            Ok(run) => {
                self.0.wake.notify_one();
                text_result(format_run(&run, true))
            }
            Err(error) => store_error(error),
        }
    }
}

#[async_trait::async_trait]
impl Tool for StopTool {
    fn definition(&self) -> ToolDefinition {
        definition(
            STOP_RETRY.0,
            STOP_DESCRIPTION,
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["run_id"],
                "properties": {
                    "run_id": {"type": "string"},
                    "expected_revision": {"type": "integer"}
                }
            }),
        )
    }

    fn retry_safety(&self) -> RetrySafety {
        STOP_RETRY.1
    }

    async fn execute(&self, arguments: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        let args = match decode_strict_json::<StopArgs>(arguments.get(), &["run_id"]) {
            Ok(args) => args,
            Err(message) => return preflight_error(message),
        };
        let service = match self.0.service() {
            Ok(service) => service,
            Err(result) => return result,
        };
        match service.stop(&args.run_id, args.expected_revision) {
            Ok(run) => {
                self.0.wake.notify_one();
                text_result(format_run(&run, false))
            }
            Err(error) => store_error(error),
        }
    }
}

// SECTION: format

/// A run as text: one summary line, and with `steps` one line per node.
pub fn format_run(run: &Run, steps: bool) -> String {
    let mut out = format!(
        "{} {} status={} revision={}",
        run.id,
        run.name,
        run.state.phase.as_str(),
        run.revision
    );
    if !run.state.message.is_empty() {
        out.push_str(&format!(" message={:?}", run.state.message));
    }
    if run.state.phase == RunPhase::Waiting || run.state.phase == RunPhase::Paused {
        for node in crate::engine::waiting_nodes(&run.state) {
            out.push_str(&format!(
                "\n  needs decision: {} ({:?}) {}",
                node.id, node.phase, node.message
            ));
        }
    }
    if steps {
        for node in run.state.nodes.values() {
            out.push_str(&format!(
                "\n  {} {:?} {:?} attempts={}",
                node.id, node.kind, node.phase, node.attempts
            ));
            if !node.message.is_empty() {
                out.push_str(&format!(
                    " message={:?}",
                    crate::engine::bound(&node.message)
                        .chars()
                        .take(300)
                        .collect::<String>()
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
