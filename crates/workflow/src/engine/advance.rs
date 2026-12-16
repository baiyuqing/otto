//! Run setup, decisions, stop and the per-node progress loop.

use super::*;

/// A new run's state: resolves the workflow parameters from the
/// definition's `spec.arguments` and the submitted `overrides`.
pub fn init(
    run_id: &str,
    bundle: &Bundle,
    overrides: &BTreeMap<String, String>,
    now_ms: i64,
) -> Result<RunState, String> {
    let declared = &bundle.document.spec.arguments.parameters;
    for name in overrides.keys() {
        if !declared.iter().any(|p| &p.name == name) {
            return Err(format!("unknown workflow parameter {name:?}"));
        }
    }
    let mut parameters = BTreeMap::new();
    for parameter in declared {
        let value = overrides
            .get(&parameter.name)
            .or(parameter.value.as_ref())
            .or(parameter.default.as_ref())
            .ok_or_else(|| format!("workflow parameter {:?} needs a value", parameter.name))?;
        if !parameter.allowed.is_empty() && !parameter.allowed.contains(value) {
            return Err(format!(
                "workflow parameter {:?} must be one of {}",
                parameter.name,
                parameter.allowed.join(", ")
            ));
        }
        if value.len() > template::MAX_RENDERED_BYTES {
            return Err(format!(
                "workflow parameter {:?} is too large",
                parameter.name
            ));
        }
        parameters.insert(parameter.name.clone(), value.clone());
    }
    Ok(RunState {
        run_id: run_id.to_string(),
        phase: RunPhase::Running,
        parameters,
        nodes: BTreeMap::new(),
        started_at_ms: now_ms,
        deadline_ms: bundle
            .document
            .spec
            .active_deadline_seconds
            .map(|s| now_ms.saturating_add((s as i64).saturating_mul(1000))),
        main_phase: None,
        message: String::new(),
        stop_phase: None,
    })
}

/// Requests a stop. Returns false when the run is already final or
/// stopping, so a repeated stop is a no-op.
pub fn stop(state: &mut RunState) -> bool {
    if state.phase.is_final() || state.phase == RunPhase::Stopping {
        return false;
    }
    state.phase = RunPhase::Stopping;
    state.stop_phase = Some(RunPhase::Stopped);
    state.message = "stopped by request".into();
    true
}

/// The result of a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decided {
    /// The decision changed the node.
    Applied,
    /// The same decision was already applied; nothing changed.
    AlreadyApplied,
}

/// Applies a human decision to `node`. A decision that does not fit the
/// node's phase is an error (a conflict), except that repeating the
/// decision that put the node in its current phase is a no-op.
pub fn decide(state: &mut RunState, node_id: &str, decision: Decision) -> Result<Decided, String> {
    if state.phase.is_final() || state.phase == RunPhase::Stopping {
        return Err(format!("run is {}", state.phase.as_str()));
    }
    let node = state
        .nodes
        .get_mut(node_id)
        .ok_or_else(|| format!("unknown node {node_id:?}"))?;
    use Decision::*;
    let next = match (node.kind, node.phase, decision) {
        (NodeKind::Suspend, NodePhase::Waiting, Approve) => NodePhase::Succeeded,
        (NodeKind::Suspend, NodePhase::Waiting, Reject) => NodePhase::Failed,
        (_, NodePhase::Interrupted, Retry) => NodePhase::Pending,
        (_, NodePhase::Interrupted, Skip) => NodePhase::Succeeded,
        (_, NodePhase::Interrupted, Fail) => NodePhase::Failed,
        (NodeKind::Suspend, NodePhase::Succeeded, Approve)
        | (NodeKind::Suspend, NodePhase::Failed, Reject) => {
            return Ok(Decided::AlreadyApplied);
        }
        (_, phase, _) => {
            return Err(format!(
                "node {node_id:?} is {} and cannot take {decision:?}",
                phase_name(phase)
            ));
        }
    };
    node.phase = next;
    node.due_at_ms = None;
    node.message = match decision {
        Approve => "approved".into(),
        Reject => "rejected".into(),
        Retry => String::new(),
        Skip => "skipped by decision".into(),
        Fail => "failed by decision".into(),
    };
    if decision == Skip {
        node.result = Some(String::new());
    }
    Ok(Decided::Applied)
}

/// Advances the run: creates the nodes that became ready, finishes the
/// containers whose children are final, and returns the work to execute.
/// Idempotent: calling it again without a new outcome returns only the
/// cancels of a stopping run.
pub fn advance(state: &mut RunState, bundle: &Bundle, now_ms: i64) -> Vec<Command> {
    let mut commands = Vec::new();
    if state.phase.is_final() {
        return commands;
    }
    if state.phase != RunPhase::Stopping
        && state.deadline_ms.is_some_and(|deadline| now_ms >= deadline)
    {
        state.phase = RunPhase::Stopping;
        state.stop_phase = Some(RunPhase::Failed);
        state.message = "activeDeadlineSeconds exceeded".into();
    }
    if state.phase == RunPhase::Stopping {
        finish_stopping(state, &mut commands);
        return commands;
    }
    if !state.nodes.contains_key(ROOT) {
        let entry = bundle.document.spec.entrypoint.clone();
        create_top(state, bundle, ROOT, &entry);
    }
    let paused = state
        .nodes
        .values()
        .any(|n| n.phase == NodePhase::Interrupted);
    let limit = bundle.document.spec.parallelism.map(|p| p as usize);
    let running = state
        .nodes
        .values()
        .filter(|n| is_work(n.kind) && n.phase == NodePhase::Running)
        .count();
    let mut budget = match (paused, limit) {
        (true, _) => 0,
        (false, Some(limit)) => limit.saturating_sub(running),
        (false, None) => usize::MAX,
    };
    let workflow_name = bundle.document.metadata.name.clone();
    progress(
        state,
        bundle,
        &workflow_name,
        ROOT,
        now_ms,
        &mut budget,
        &mut commands,
    );
    let root_phase = state.nodes[ROOT].phase;
    if root_phase.is_final() {
        state.main_phase = Some(root_phase);
        let exit = bundle.document.spec.on_exit.clone();
        if !exit.is_empty() {
            if !state.nodes.contains_key(EXIT) {
                create_top(state, bundle, EXIT, &exit);
            }
            progress(
                state,
                bundle,
                &workflow_name,
                EXIT,
                now_ms,
                &mut budget,
                &mut commands,
            );
        }
    }
    settle_run(state, bundle);
    commands
}

pub(super) fn is_work(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Agent | NodeKind::Tool)
}

pub(super) fn kind_of(template: &Template) -> NodeKind {
    if template.agent.is_some() {
        NodeKind::Agent
    } else if template.tool.is_some() {
        NodeKind::Tool
    } else if template.suspend.is_some() {
        NodeKind::Suspend
    } else if template.dag.is_some() {
        NodeKind::Dag
    } else {
        NodeKind::Steps
    }
}

/// The children of a container template, in definition order.
pub(super) fn calls_of(template: &Template) -> Vec<Call<'_>> {
    match (&template.dag, &template.steps) {
        (Some(dag), _) => dag.tasks.iter().map(|t| t.call()).collect(),
        (_, Some(groups)) => groups.iter().flatten().map(|s| s.call()).collect(),
        _ => Vec::new(),
    }
}

pub(super) fn blank(
    id: &str,
    name: &str,
    parent: Option<&str>,
    scope: Scope,
    template: &str,
) -> Node {
    Node {
        id: id.to_string(),
        name: name.to_string(),
        parent: parent.map(str::to_string),
        scope,
        template: template.to_string(),
        kind: NodeKind::Steps,
        phase: NodePhase::Pending,
        inputs: BTreeMap::new(),
        children: Vec::new(),
        group: 0,
        attempts: 0,
        due_at_ms: None,
        result: None,
        outputs: BTreeMap::new(),
        message: String::new(),
        failure_handled: false,
        items: Vec::new(),
        item: None,
    }
}

/// Fills a template's declared inputs from rendered arguments and defaults.
pub(super) fn resolve_inputs(
    template: &Template,
    given: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    let mut inputs = BTreeMap::new();
    for parameter in &template.inputs.parameters {
        let value = given
            .get(&parameter.name)
            .or(parameter.value.as_ref())
            .or(parameter.default.as_ref())
            .ok_or_else(|| format!("input {:?} has no value", parameter.name))?;
        if !parameter.allowed.is_empty() && !parameter.allowed.contains(value) {
            return Err(format!(
                "input {:?} must be one of {}",
                parameter.name,
                parameter.allowed.join(", ")
            ));
        }
        inputs.insert(parameter.name.clone(), value.clone());
    }
    Ok(inputs)
}

/// Creates the root or exit node from a template of the run's document.
pub(super) fn create_top(state: &mut RunState, bundle: &Bundle, id: &str, template_name: &str) {
    let mut node = blank(id, id, None, None, template_name);
    match bundle.template(&None, template_name) {
        Some(template) => {
            node.kind = kind_of(template);
            match resolve_inputs(template, BTreeMap::new()) {
                Ok(inputs) => node.inputs = inputs,
                Err(error) => fail_node(&mut node, error),
            }
        }
        None => fail_node(&mut node, format!("unknown template {template_name:?}")),
    }
    state.nodes.insert(id.to_string(), node);
}

pub(super) fn fail_node(node: &mut Node, message: String) {
    node.phase = NodePhase::Failed;
    node.message = message;
}

/// Renders the attempt a leaf node runs next (or, after a crash, the
/// attempt it was running): the same state always renders the same work
/// and the same idempotency key.
pub fn render_attempt(state: &RunState, bundle: &Bundle, node_id: &str) -> Result<Attempt, String> {
    let node = state
        .nodes
        .get(node_id)
        .ok_or_else(|| format!("unknown node {node_id:?}"))?;
    let template = bundle
        .template(&node.scope, &node.template)
        .ok_or_else(|| format!("unknown template {:?}", node.template))?;
    let ctx = Ctx {
        state,
        workflow_name: &bundle.document.metadata.name,
        inputs: &node.inputs,
        siblings: None,
        item: None,
        attempt: Some((node_id, node.attempts)),
    };
    let work = if let Some(agent) = &template.agent {
        Work::Agent {
            agent: agent.name.clone(),
            model: agent.model.clone(),
            prompt: ctx.render(&agent.prompt)?,
        }
    } else if let Some(tool) = &template.tool {
        Work::Tool {
            name: tool.name.clone(),
            arguments: ctx.render_json(&tool.arguments)?,
        }
    } else {
        return Err(format!("node {node_id:?} is not an agent or tool step"));
    };
    let timeout_ms = template
        .timeout
        .as_deref()
        .and_then(|t| crate::duration::parse(t).ok())
        .map(|d| d.as_millis() as u64);
    Ok(Attempt {
        node: node_id.to_string(),
        attempt: node.attempts,
        idempotency_key: idempotency_key(&state.run_id, node_id, node.attempts),
        work,
        timeout_ms,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn progress(
    state: &mut RunState,
    bundle: &Bundle,
    workflow_name: &str,
    id: &str,
    now_ms: i64,
    budget: &mut usize,
    commands: &mut Vec<Command>,
) {
    let Some(node) = state.nodes.get(id).cloned() else {
        return;
    };
    if node.phase.is_final() {
        return;
    }
    match node.kind {
        NodeKind::Agent | NodeKind::Tool => {
            let due = match node.phase {
                NodePhase::Pending => true,
                NodePhase::Retrying => node.due_at_ms.is_none_or(|due| due <= now_ms),
                _ => false,
            };
            if !due || *budget == 0 {
                return;
            }
            let entry = state.nodes.get_mut(id).expect("node");
            entry.attempts += 1;
            entry.phase = NodePhase::Running;
            entry.due_at_ms = None;
            match render_attempt(state, bundle, id) {
                Ok(attempt) => {
                    *budget -= 1;
                    commands.push(Command::Start(attempt));
                }
                Err(error) => fail_node(state.nodes.get_mut(id).expect("node"), error),
            }
        }
        NodeKind::Suspend => match node.phase {
            NodePhase::Pending => {
                let template = bundle.template(&node.scope, &node.template);
                let suspend = template.and_then(|t| t.suspend.as_ref());
                let due = suspend
                    .and_then(|s| s.duration.as_deref())
                    .and_then(|d| crate::duration::parse(d).ok())
                    .map(|d| now_ms.saturating_add(d.as_millis() as i64));
                let ctx = Ctx {
                    state,
                    workflow_name,
                    inputs: &node.inputs,
                    siblings: None,
                    item: None,
                    attempt: None,
                };
                let prompt = match suspend.map(|s| s.prompt.as_str()).unwrap_or_default() {
                    "" => format!("Approve step {}?", node.name),
                    text => match ctx.render(text) {
                        Ok(prompt) => prompt,
                        Err(error) => {
                            fail_node(state.nodes.get_mut(id).expect("node"), error);
                            return;
                        }
                    },
                };
                let entry = state.nodes.get_mut(id).expect("node");
                entry.phase = NodePhase::Waiting;
                entry.due_at_ms = due;
                entry.message = prompt.clone();
                commands.push(Command::Gate {
                    node: id.to_string(),
                    prompt,
                });
            }
            NodePhase::Waiting if node.due_at_ms.is_some_and(|due| due <= now_ms) => {
                let entry = state.nodes.get_mut(id).expect("node");
                entry.phase = NodePhase::Succeeded;
                entry.due_at_ms = None;
                entry.message = "resumed after its duration".into();
            }
            _ => {}
        },
        NodeKind::Expand => {
            for child in &node.children {
                progress(
                    state,
                    bundle,
                    workflow_name,
                    child,
                    now_ms,
                    budget,
                    commands,
                );
            }
            settle_expand(state, id);
        }
        NodeKind::Dag => progress_dag(state, bundle, workflow_name, id, now_ms, budget, commands),
        NodeKind::Steps => {
            progress_steps(state, bundle, workflow_name, id, now_ms, budget, commands)
        }
    }
}
