//! Parent-owned durable goal transitions.
use std::sync::Arc;

use otto_core::goal::{Goal, GoalError, Phase};
use otto_core::model::{OperationDisposition, Role, ToolDefinition};
use otto_core::tool::ToolResult;
use otto_redact::redactor::Redactor;
use otto_transcript::Session;
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use tokio_util::sync::CancellationToken;

use otto_tool::{Tool, definition, empty_as_none, error_result, preflight_error, text_result};

pub const MANAGE_GOAL_RETRY: (&str, otto_core::model::RetrySafety) =
    ("manage_goal", otto_core::model::RetrySafety::NonIdempotent);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    action: String,
    revision: Option<u64>,
    objective: Option<String>,
    #[serde(default, deserialize_with = "empty_as_none")]
    criteria: Option<Vec<String>>,
    note: Option<String>,
    #[serde(default, deserialize_with = "empty_as_none")]
    evidence: Option<Vec<String>>,
    user_message_id: Option<String>,
    user_quote: Option<String>,
    max_retries: Option<u8>,
}

const INVALID_GOAL: &str = "invalid goal: check objective, criteria, evidence and length limits";

pub struct ManageGoal {
    session: Arc<dyn Session + Send + Sync>,
    redactor: Redactor,
}

impl ManageGoal {
    pub fn new(session: Arc<dyn Session + Send + Sync>, values: &[String]) -> Self {
        Self {
            session,
            redactor: Redactor::new(values),
        }
    }

    fn user_reference(&self, args: &Args) -> bool {
        let (Some(id), Some(quote)) = (&args.user_message_id, &args.user_quote) else {
            return false;
        };
        !quote.trim().is_empty()
            && self.session.messages().iter().any(|m| {
                m.role == Role::User
                    && (m.id == *id || m.input_id == *id)
                    && m.text().contains(quote)
            })
    }

    fn evidence_exists(&self, reference: &str) -> bool {
        if let Some(id) = reference.strip_prefix("operation:") {
            return self
                .session
                .operation_ledger()
                .operation_for_tool_call(id)
                .is_some_and(|record| {
                    !record.corrupt
                        && record.terminal.as_ref().is_some_and(|outcome| {
                            outcome.disposition == OperationDisposition::Succeeded
                        })
                });
        }
        if let Some(id) = reference.strip_prefix("user:") {
            return self.session.messages().iter().any(|m| {
                m.role == Role::User
                    && (m.id == id || m.input_id == id)
                    && !m.text().trim().is_empty()
            });
        }
        false
    }
}

#[async_trait::async_trait]
impl Tool for ManageGoal {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        MANAGE_GOAL_RETRY.1
    }
    fn definition(&self) -> ToolDefinition {
        definition(
            "manage_goal",
            "Record durable parent goal state without running work. Draft a bounded objective; ask if acceptance is unclear. \
             Activate only when observable criteria and user opt-in are clear. For draft, activate, pause, cancel, and resume, \
             cite the real user input ID and exact quote expressing that intention. For achieved, provide one reference per criterion in order: \
             operation:<successful tool-call ID> or user:<message ID> for explicit acceptance. Inspect the evidence for actual coverage. \
             Retry with a materially different approach; the retry cap persists. For any existing goal, supply its current revision. \
             Returns updated state or an error; a failed persistence operation may require session recovery.",
            json!({
                "type":"object", "additionalProperties":false,
                "properties":{
                    "action":{"type":"string","enum":["draft","activate","achieved","blocked","retry_exhausted","awaiting_user","failed","retry","pause","cancel","resume"]},
                    "revision":{"type":"integer","minimum":1},
                    "objective":{"type":"string"},"criteria":{"type":"array","items":{"type":"string"}},
                    "note":{"type":"string"},"evidence":{"type":"array","items":{"type":"string"}},
                    "user_message_id":{"type":"string"},"user_quote":{"type":"string"},"max_retries":{"type":"integer","minimum":0,"maximum":10}
                }, "required":["action"]
            }),
        )
    }

    async fn execute(&self, arguments: &RawValue, cancel: &CancellationToken) -> ToolResult {
        if cancel.is_cancelled() {
            return preflight_error(otto_tool::CONTEXT_CANCELED);
        }
        let args: Args = match serde_json::from_str(arguments.get()) {
            Ok(v) => v,
            Err(e) => return preflight_error(e),
        };
        let previous = self.session.goal();
        if previous.as_ref().map(|g| g.revision()) != args.revision {
            return preflight_error("goal revision mismatch; reload the current goal");
        }
        let clean = |s: &str| self.redactor.redact_string(s.trim());
        let note = args.note.as_deref().map(clean).unwrap_or_default();
        let authorized = self.user_reference(&args);
        let goal = if args.action == "draft" {
            if previous
                .as_ref()
                .is_some_and(|g| matches!(g.phase(), Phase::Open { .. }))
            {
                return preflight_error("cancel the open goal before replacing it");
            }
            if !authorized {
                return preflight_error("reference the user message requesting the goal");
            }
            let Some(objective) = args.objective.as_deref() else {
                return preflight_error("objective is required");
            };
            let revision = match &previous {
                Some(old) => match old.revision().checked_add(1) {
                    Some(revision) => revision,
                    None => return preflight_error("goal revision exhausted"),
                },
                None => 1,
            };
            let criteria = args
                .criteria
                .as_ref()
                .map(|v| v.iter().map(|s| clean(s)).collect())
                .unwrap_or_default();
            let max_retries = match args.max_retries {
                Some(max) if max > 10 => {
                    return preflight_error("max_retries must be at most 10");
                }
                Some(max) => max,
                None => otto_core::goal::DEFAULT_RETRIES,
            };
            match Goal::new_draft(revision, clean(objective), criteria, max_retries) {
                Ok(goal) => goal,
                Err(_) => return preflight_error(INVALID_GOAL),
            }
        } else {
            let Some(current) = previous.as_ref() else {
                return preflight_error("draft a goal first");
            };
            let Some(goal) = current.bump_revision() else {
                return preflight_error("goal revision exhausted");
            };
            let next = match args.action.as_str() {
                "activate" if authorized => goal.activate(
                    args.criteria
                        .as_ref()
                        .map(|criteria| criteria.iter().map(|s| clean(s)).collect()),
                ),
                "achieved" if goal.needs_disposition() => {
                    let Some(evidence) = &args.evidence else {
                        return preflight_error("one evidence reference per criterion is required");
                    };
                    if evidence.len() != goal.criteria().len()
                        || !evidence.iter().all(|s| self.evidence_exists(s))
                    {
                        return preflight_error(
                            "each criterion needs an existing successful operation or user acceptance reference",
                        );
                    }
                    goal.achieve(evidence.iter().map(|s| clean(s)).collect())
                }
                "blocked" => goal.block(note),
                "retry_exhausted" => goal.retry_exhausted(note),
                "awaiting_user" => goal.await_user(note),
                "failed" => goal.fail(note),
                "retry" => goal.retry(note),
                "pause" if authorized => goal.pause(note),
                "cancel" if authorized => goal.cancel(note),
                "resume" if authorized => goal.resume(note),
                _ => Err(GoalError::Transition),
            };
            match next {
                Ok(goal) => goal,
                Err(GoalError::Invalid) => return preflight_error(INVALID_GOAL),
                Err(GoalError::Transition) => {
                    return preflight_error(
                        "invalid transition, missing note, retry limit, or missing explicit user reference; goal unchanged",
                    );
                }
            }
        };
        match self
            .session
            .compare_and_set_goal(previous.as_ref(), &goal)
            .await
        {
            Ok(true) => text_result(format!(
                "Goal updated: {}",
                serde_json::to_string(&goal).unwrap_or_default()
            )),
            Ok(false) => preflight_error("goal changed concurrently; reload before retrying"),
            Err(e) => error_result(format!(
                "goal save failed; recover session before retrying: {e}"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otto_core::goal::OpenExecution;
    use otto_transcript::MemorySession;

    fn ready_goal(objective: &str, criterion: &str, max_retries: u8) -> Goal {
        Goal::new_draft(1, objective.into(), vec![criterion.into()], max_retries)
            .unwrap()
            .activate(None)
            .unwrap()
    }

    #[tokio::test]
    async fn resume_waiting_children_requires_authorized_user_reference_and_clears_wait() {
        let session = Arc::new(MemorySession::new());
        let goal = ready_goal("Verify export", "Export tests pass", 2)
            .wait_for_children(vec!["task-1".into()])
            .unwrap();
        assert!(session.compare_and_set_goal(None, &goal).await.unwrap());
        let user = otto_core::model::Message {
            id: "user-1".into(),
            role: Role::User,
            blocks: vec![otto_core::model::Block::text(
                "Please resume the export goal",
            )],
            ..Default::default()
        };
        session.append(user).await.unwrap();
        let tool = ManageGoal::new(session.clone(), &[]);
        let cancel = CancellationToken::new();
        let args = RawValue::from_string(
            json!({
                "action":"resume", "revision":1,
                "user_message_id":"user-1", "user_quote":"resume the export goal"
            })
            .to_string(),
        )
        .unwrap();
        assert!(!tool.execute(&args, &cancel).await.is_error);
        let resumed = session.goal().unwrap();
        assert_eq!(resumed.open_execution(), Some(&OpenExecution::Ready));
        assert!(resumed.waiting_children().is_empty());
        assert_eq!(resumed.revision(), 2);
    }

    #[tokio::test]
    async fn activation_keeps_draft_criteria_and_achievement_accepts_input_id() {
        let session = Arc::new(MemorySession::new());
        let draft = Goal::new_draft(
            1,
            "Verify export".into(),
            vec!["Owner verifies export".into()],
            2,
        )
        .unwrap();
        assert!(session.compare_and_set_goal(None, &draft).await.unwrap());
        session
            .append(otto_core::model::Message {
                id: "internal-message".into(),
                input_id: "visible-input".into(),
                role: Role::User,
                blocks: vec![otto_core::model::Block::text(
                    "Activate the goal; I verified the export",
                )],
                ..Default::default()
            })
            .await
            .unwrap();
        let tool = ManageGoal::new(session.clone(), &[]);
        for request in [
            json!({"action":"activate","revision":1,"criteria":[],"user_message_id":"visible-input","user_quote":"Activate the goal"}),
            json!({"action":"achieved","revision":2,"evidence":["user:visible-input"]}),
        ] {
            let args = RawValue::from_string(request.to_string()).unwrap();
            let result = tool.execute(&args, &Default::default()).await;
            assert!(!result.is_error, "{}", result.content);
        }
        let goal = session.goal().unwrap();
        assert_eq!(goal.criteria(), draft.criteria());
        assert!(matches!(goal.phase(), Phase::Achieved { .. }));
    }

    #[tokio::test]
    async fn goal_retry_limit_stops_new_attempts_without_failing_the_goal() {
        let session = Arc::new(MemorySession::new());
        let goal = ready_goal("Verify export", "Export tests pass", 1)
            .interrupt("stopped".into())
            .unwrap();
        assert!(session.compare_and_set_goal(None, &goal).await.unwrap());
        let tool = ManageGoal::new(session.clone(), &[]);
        let cancel = CancellationToken::default();
        let retry = |revision| {
            RawValue::from_string(
                json!({"action":"retry", "revision":revision, "note":"Use a clean fixture"})
                    .to_string(),
            )
            .unwrap()
        };
        assert!(!tool.execute(&retry(1), &cancel).await.is_error);
        let previous = session.goal().unwrap();
        assert_eq!(previous.retries(), 1);
        assert_eq!(previous.open_execution(), Some(&OpenExecution::Ready));
        let interrupted = previous.interrupt("stopped again".into()).unwrap();
        assert!(
            session
                .compare_and_set_goal(Some(&previous), &interrupted)
                .await
                .unwrap()
        );
        tool.execute(&retry(previous.revision()), &cancel).await;
        let stopped = session.goal().unwrap();
        assert_eq!(
            stopped.open_execution(),
            Some(&OpenExecution::RetryExhausted)
        );
        assert!(
            tool.execute(&retry(stopped.revision()), &cancel)
                .await
                .is_error
        );
        assert_eq!(session.goal(), Some(stopped));
    }
}

#[cfg(test)]
mod tool_tests;
