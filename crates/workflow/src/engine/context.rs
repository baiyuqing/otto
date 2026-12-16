//! Bounds, idempotency keys, variable lookup and retry timing.

use super::*;

/// The longest stored result of one node, in bytes.
pub const MAX_RESULT_BYTES: usize = 64 * 1024;
pub(super) const TRUNCATED: &str = "\n[truncated]";

/// Cuts `text` to [`MAX_RESULT_BYTES`] at a character boundary.
pub fn bound(text: &str) -> String {
    if text.len() <= MAX_RESULT_BYTES {
        return text.to_string();
    }
    let mut end = MAX_RESULT_BYTES - TRUNCATED.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{TRUNCATED}", &text[..end])
}

/// The idempotency key of one attempt: stable across a crash and a replay
/// of the same attempt, different for every new attempt.
pub fn idempotency_key(run_id: &str, node: &str, attempt: u32) -> String {
    let node: String = node
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' => c,
            _ => '-',
        })
        .collect();
    format!("wf-{run_id}-{node}-{attempt}")
}

pub(super) fn phase_name(phase: NodePhase) -> &'static str {
    match phase {
        NodePhase::Pending => "Pending",
        NodePhase::Running => "Running",
        NodePhase::Retrying => "Retrying",
        NodePhase::Waiting => "Waiting",
        NodePhase::Interrupted => "Interrupted",
        NodePhase::Succeeded => "Succeeded",
        NodePhase::Failed => "Failed",
        NodePhase::Errored => "Error",
        NodePhase::Skipped => "Skipped",
        NodePhase::Omitted => "Omitted",
    }
}

/// What `{{...}}` can see at one point of a run.
pub(super) struct Ctx<'a> {
    pub(super) state: &'a RunState,
    pub(super) workflow_name: &'a str,
    pub(super) inputs: &'a BTreeMap<String, String>,
    /// The container whose children are `tasks.*` / `steps.*`.
    pub(super) siblings: Option<&'a Node>,
    pub(super) item: Option<&'a serde_json::Value>,
    /// The leaf node id and attempt, for `node.*`.
    pub(super) attempt: Option<(&'a str, u32)>,
}

impl Ctx<'_> {
    pub(super) fn lookup(&self, name: &str) -> Option<String> {
        let parts: Vec<&str> = name.split('.').collect();
        match parts.as_slice() {
            ["workflow", "name"] => Some(self.workflow_name.to_string()),
            ["workflow", "uid"] => Some(self.state.run_id.clone()),
            ["workflow", "status"] => self.state.main_phase.map(|p| phase_name(p).to_string()),
            ["workflow", "parameters", p] => self.state.parameters.get(*p).cloned(),
            ["inputs", "parameters", p] => self.inputs.get(*p).cloned(),
            ["item", ..] => template::item_lookup(self.item?, name),
            ["node", "idempotencyKey"] => {
                let (node, attempt) = self.attempt?;
                Some(idempotency_key(&self.state.run_id, node, attempt))
            }
            ["node", "attempt"] => self.attempt.map(|(_, a)| a.to_string()),
            ["tasks" | "steps", task, rest @ ..] => {
                let parent = self.siblings?;
                let node = parent
                    .children
                    .iter()
                    .filter_map(|id| self.state.nodes.get(id))
                    .find(|n| n.name == *task)?;
                match rest {
                    ["status"] => Some(phase_name(node.phase).to_string()),
                    ["outputs", "result"] => node.result.clone(),
                    ["outputs", "parameters", p] => node.outputs.get(*p).cloned(),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn render(&self, text: &str) -> Result<String, String> {
        template::render(text, &|name| self.lookup(name))
    }

    pub(super) fn render_json(
        &self,
        value: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        template::render_json(value, &|name| self.lookup(name))
    }
}

/// The retry strategy of a leaf: its own, or the run's default.
pub(super) fn retry_strategy<'a>(
    bundle: &'a Bundle,
    template: &'a Template,
) -> Option<&'a RetryStrategy> {
    template
        .retry_strategy
        .as_ref()
        .or(bundle.document.spec.retry_strategy.as_ref())
}

/// Whether a failed attempt is retried and after how long, in ms.
pub(super) fn retry_delay(
    strategy: Option<&RetryStrategy>,
    attempts: u32,
    outcome: &Outcome,
) -> Option<i64> {
    let strategy = strategy?;
    if attempts > strategy.limit {
        return None;
    }
    let eligible = match (strategy.retry_policy, outcome) {
        (_, Outcome::Succeeded { .. } | Outcome::Interrupted { .. }) => false,
        (RetryPolicy::Always, _) => true,
        (RetryPolicy::OnFailure, Outcome::Failed { .. }) => true,
        (RetryPolicy::OnError, Outcome::Errored { .. }) => true,
        (RetryPolicy::OnTransientError, Outcome::Errored { transient, .. }) => *transient,
        _ => false,
    };
    if !eligible {
        return None;
    }
    let Some(backoff) = &strategy.backoff else {
        return Some(0);
    };
    let base = backoff
        .duration
        .as_deref()
        .and_then(|d| crate::duration::parse(d).ok())
        .map_or(1000, |d| d.as_millis() as i64);
    let factor = i64::from(backoff.factor.unwrap_or(2).max(1));
    let exponent = attempts.saturating_sub(1).min(30);
    let mut delay = base.saturating_mul(factor.saturating_pow(exponent));
    if let Some(cap) = backoff
        .max_duration
        .as_deref()
        .and_then(|d| crate::duration::parse(d).ok())
    {
        delay = delay.min(cap.as_millis() as i64);
    }
    Some(delay)
}
