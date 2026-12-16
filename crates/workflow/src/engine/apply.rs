//! Folding attempt outcomes in and settling the run phase.

use super::*;

/// Whether [`apply`] changed the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Recorded,
    /// The outcome is for an attempt that is no longer current (a repeat
    /// delivery, or the node moved on); nothing changed.
    Stale,
}

/// Records how attempt `attempt` of `node_id` ended. Applying the same
/// outcome twice is a no-op, so an at-least-once delivery is safe.
pub fn apply(
    state: &mut RunState,
    bundle: &Bundle,
    node_id: &str,
    attempt: u32,
    outcome: &Outcome,
    now_ms: i64,
) -> Applied {
    let stopping = state.phase == RunPhase::Stopping || state.phase.is_final();
    let Some(node) = state.nodes.get(node_id) else {
        return Applied::Stale;
    };
    if node.phase != NodePhase::Running || node.attempts != attempt {
        return Applied::Stale;
    }
    let template = bundle.template(&node.scope, &node.template).cloned();
    let entry = state.nodes.get_mut(node_id).expect("node");
    match outcome {
        Outcome::Succeeded { result } => {
            entry.result = Some(bound(result));
            entry.phase = NodePhase::Succeeded;
            entry.message.clear();
            if let Some(template) = &template
                && let Err(error) = extract_outputs(entry, template)
            {
                entry.phase = NodePhase::Failed;
                entry.message = error;
            }
        }
        Outcome::Interrupted { message } => {
            entry.phase = if stopping {
                NodePhase::Errored
            } else {
                NodePhase::Interrupted
            };
            entry.message = bound(message);
        }
        Outcome::Failed { message } | Outcome::Errored { message, .. } => {
            let delay = if stopping {
                None
            } else {
                template
                    .as_ref()
                    .and_then(|t| retry_delay(retry_strategy(bundle, t), entry.attempts, outcome))
            };
            entry.message = bound(message);
            match delay {
                Some(delay) => {
                    entry.phase = NodePhase::Retrying;
                    entry.due_at_ms = Some(now_ms.saturating_add(delay));
                }
                None => {
                    entry.phase = if matches!(outcome, Outcome::Failed { .. }) {
                        NodePhase::Failed
                    } else {
                        NodePhase::Errored
                    };
                }
            }
        }
    }
    Applied::Recorded
}

/// Fills a succeeded node's output parameters from its result as JSON.
pub(super) fn extract_outputs(node: &mut Node, template: &Template) -> Result<(), String> {
    if template.outputs.parameters.is_empty() {
        return Ok(());
    }
    let text = node.result.clone().unwrap_or_default();
    let value: serde_json::Value = serde_json::from_str(text.trim())
        .map_err(|_| "output parameters need a JSON result".to_string())?;
    for output in &template.outputs.parameters {
        let found = template::json_path(&value, &output.value_from.json_path).ok_or_else(|| {
            format!(
                "output {:?}: {} not found in the result",
                output.name, output.value_from.json_path
            )
        })?;
        node.outputs
            .insert(output.name.clone(), bound(&template::value_text(found)));
    }
    Ok(())
}

/// Recomputes the run phase from its nodes.
pub(super) fn settle_run(state: &mut RunState, bundle: &Bundle) {
    if state.phase.is_final() || state.phase == RunPhase::Stopping {
        return;
    }
    let root = state.nodes.get(ROOT).map(|n| n.phase);
    let exit_needed = !bundle.document.spec.on_exit.is_empty();
    let exit = state.nodes.get(EXIT).map(|n| n.phase);
    if let Some(root) = root
        && root.is_final()
        && (!exit_needed || exit.is_some_and(NodePhase::is_final))
    {
        let exit_failed = exit.is_some_and(|p| matches!(p, NodePhase::Failed | NodePhase::Errored));
        state.phase = if root == NodePhase::Succeeded && !exit_failed {
            RunPhase::Succeeded
        } else {
            RunPhase::Failed
        };
        if state.phase == RunPhase::Failed && state.message.is_empty() {
            state.message = first_failure(state).unwrap_or_else(|| "a step failed".into());
        }
        return;
    }
    let leaves = state.nodes.values().filter(|n| {
        n.kind != NodeKind::Dag && n.kind != NodeKind::Steps && n.kind != NodeKind::Expand
    });
    let (mut interrupted, mut active, mut waiting) = (false, false, false);
    for node in leaves {
        match node.phase {
            NodePhase::Interrupted => interrupted = true,
            NodePhase::Waiting => waiting = true,
            NodePhase::Pending | NodePhase::Running | NodePhase::Retrying => active = true,
            _ => {}
        }
    }
    state.phase = if interrupted {
        RunPhase::Paused
    } else if waiting && !active {
        RunPhase::Waiting
    } else {
        RunPhase::Running
    };
}

pub(super) fn first_failure(state: &RunState) -> Option<String> {
    state
        .nodes
        .values()
        .filter(|n| matches!(n.kind, NodeKind::Agent | NodeKind::Tool | NodeKind::Suspend))
        .find(|n| matches!(n.phase, NodePhase::Failed | NodePhase::Errored) && !n.failure_handled)
        .map(|n| format!("step {} failed: {}", n.id, n.message))
}

/// Cancels the running attempts of a stopping run and, once none is left,
/// ends the run: every unfinished node becomes omitted.
pub(super) fn finish_stopping(state: &mut RunState, commands: &mut Vec<Command>) {
    let mut running = false;
    for node in state.nodes.values_mut() {
        if is_work(node.kind) && node.phase == NodePhase::Running {
            running = true;
            commands.push(Command::Cancel {
                node: node.id.clone(),
            });
        } else if !node.phase.is_final()
            && !matches!(
                node.kind,
                NodeKind::Dag | NodeKind::Steps | NodeKind::Expand
            )
        {
            node.phase = NodePhase::Omitted;
            node.due_at_ms = None;
            node.message = state.message.clone();
        }
    }
    if running {
        return;
    }
    for node in state.nodes.values_mut() {
        if !node.phase.is_final() {
            node.phase = NodePhase::Omitted;
        }
    }
    state.phase = state.stop_phase.unwrap_or(RunPhase::Stopped);
}

/// Every node waiting for a decision, for listing gates.
pub fn waiting_nodes(state: &RunState) -> Vec<&Node> {
    state
        .nodes
        .values()
        .filter(|n| matches!(n.phase, NodePhase::Waiting | NodePhase::Interrupted))
        .collect()
}
