//! DAG and steps containers: readiness, settling and expansion.

use super::*;

/// The state `depends` sees for the child named `name` of `container`.
pub(super) fn task_view(state: &RunState, container: &Node, name: &str) -> Option<TaskView> {
    let node = container
        .children
        .iter()
        .filter_map(|id| state.nodes.get(id))
        .find(|n| n.name == name)?;
    let items = (node.kind == NodeKind::Expand).then(|| {
        node.children
            .iter()
            .filter_map(|id| state.nodes.get(id))
            .filter_map(|n| n.phase.result())
            .collect()
    });
    Some(TaskView {
        result: node.phase.result(),
        items,
    })
}

pub(super) fn unhandled_failure(state: &RunState, container: &Node) -> bool {
    container
        .children
        .iter()
        .filter_map(|id| state.nodes.get(id))
        .any(|n| matches!(n.phase, NodePhase::Failed | NodePhase::Errored) && !n.failure_handled)
}

pub(super) fn all_final(state: &RunState, ids: &[String]) -> bool {
    ids.iter()
        .filter_map(|id| state.nodes.get(id))
        .all(|n| n.phase.is_final())
}

pub(super) fn has_child(container: &Node, state: &RunState, name: &str) -> bool {
    container
        .children
        .iter()
        .filter_map(|id| state.nodes.get(id))
        .any(|n| n.name == name)
}

/// Adds an omitted child for every call of `template` without a node, so
/// the run's tree shows what never ran.
pub(super) fn omit_missing(
    state: &mut RunState,
    container_id: &str,
    template: &Template,
    why: &str,
) {
    let container = state.nodes[container_id].clone();
    for call in calls_of(template) {
        if has_child(&container, state, call.name) {
            continue;
        }
        let id = format!("{container_id}.{}", call.name);
        let mut node = blank(
            &id,
            call.name,
            Some(container_id),
            container.scope.clone(),
            call.template,
        );
        node.phase = NodePhase::Omitted;
        node.message = why.to_string();
        state.nodes.insert(id.clone(), node);
        state
            .nodes
            .get_mut(container_id)
            .expect("container")
            .children
            .push(id);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn progress_dag(
    state: &mut RunState,
    bundle: &Bundle,
    workflow_name: &str,
    id: &str,
    now_ms: i64,
    budget: &mut usize,
    commands: &mut Vec<Command>,
) {
    let node = state.nodes[id].clone();
    let Some(template) = bundle.template(&node.scope, &node.template) else {
        return fail_node(
            state.nodes.get_mut(id).expect("node"),
            "template vanished".into(),
        );
    };
    let Some(dag) = &template.dag else { return };
    let fail_fast = dag.fail_fast.unwrap_or(true);
    let mut handled: std::collections::BTreeSet<String> = Default::default();
    for task in &dag.tasks {
        if let Ok(expression) = expr::parse(&task.depends_expression()) {
            handled.extend(expr::depends_handles_failure(&expression));
        }
    }
    // Spawn and progress until nothing new is created: a child that
    // finishes during this advance (a skipped task, a timed-out suspend, a
    // settled expansion) can make its dependents ready in the same advance.
    loop {
        let before = state.nodes[id].children.len();
        spawn_ready(
            state,
            bundle,
            workflow_name,
            id,
            &node,
            dag,
            fail_fast,
            &handled,
        );
        let children = state.nodes[id].children.clone();
        for child in &children {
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
        let after_progress = state.nodes[id].children.len();
        spawn_ready(
            state,
            bundle,
            workflow_name,
            id,
            &node,
            dag,
            fail_fast,
            &handled,
        );
        if state.nodes[id].children.len() == after_progress && after_progress == before {
            break;
        }
    }
    let container = state.nodes[id].clone();
    let complete = dag
        .tasks
        .iter()
        .all(|t| has_child(&container, state, &t.name));
    if !all_final(state, &container.children) {
        return;
    }
    if !complete {
        if fail_fast && unhandled_failure(state, &container) {
            omit_missing(state, id, template, "not started after a failure");
        } else {
            // Unreachable for a valid acyclic DAG; fail instead of hanging.
            omit_missing(state, id, template, "dependencies can never be met");
        }
    }
    settle_container(state, id);
}

/// Creates the node of every DAG task whose `depends` became decidable.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_ready(
    state: &mut RunState,
    bundle: &Bundle,
    workflow_name: &str,
    id: &str,
    node: &Node,
    dag: &crate::spec::Dag,
    fail_fast: bool,
    handled: &std::collections::BTreeSet<String>,
) {
    loop {
        let container = state.nodes[id].clone();
        if fail_fast && unhandled_failure(state, &container) {
            break;
        }
        let mut spawned = false;
        for task in &dag.tasks {
            if has_child(&container, state, &task.name) {
                continue;
            }
            let source = task.depends_expression();
            let ready = if source.trim().is_empty() {
                Some(true)
            } else {
                match expr::parse(&source) {
                    Ok(expression) => {
                        expr::eval_depends(&expression, &|name| task_view(state, &container, name))
                    }
                    Err(_) => Some(false),
                }
            };
            match ready {
                None => continue,
                Some(false) => {
                    let child = format!("{id}.{}", task.name);
                    let mut omitted = blank(
                        &child,
                        &task.name,
                        Some(id),
                        node.scope.clone(),
                        &task.template,
                    );
                    omitted.phase = NodePhase::Omitted;
                    omitted.message = "depends is false".into();
                    state.nodes.insert(child.clone(), omitted);
                    state.nodes.get_mut(id).expect("node").children.push(child);
                }
                Some(true) => {
                    let call = task.call();
                    let is_handled = call.continue_on_failed || handled.contains(&task.name);
                    spawn(state, bundle, workflow_name, id, &call, is_handled);
                }
            }
            spawned = true;
            break;
        }
        if !spawned {
            break;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn progress_steps(
    state: &mut RunState,
    bundle: &Bundle,
    workflow_name: &str,
    id: &str,
    now_ms: i64,
    budget: &mut usize,
    commands: &mut Vec<Command>,
) {
    let node = state.nodes[id].clone();
    let Some(template) = bundle.template(&node.scope, &node.template) else {
        return fail_node(
            state.nodes.get_mut(id).expect("node"),
            "template vanished".into(),
        );
    };
    let Some(groups) = &template.steps else {
        return;
    };
    loop {
        let container = state.nodes[id].clone();
        let Some(group) = groups.get(container.group) else {
            settle_container(state, id);
            return;
        };
        for step in group {
            if !has_child(&container, state, &step.name) {
                let call = step.call();
                spawn(
                    state,
                    bundle,
                    workflow_name,
                    id,
                    &call,
                    call.continue_on_failed,
                );
            }
        }
        let group_ids: Vec<String> = {
            let container = &state.nodes[id];
            container
                .children
                .iter()
                .filter(|child| {
                    state
                        .nodes
                        .get(*child)
                        .is_some_and(|n| group.iter().any(|s| s.name == n.name))
                })
                .cloned()
                .collect()
        };
        for child in &group_ids {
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
        if !all_final(state, &group_ids) {
            return;
        }
        let container = state.nodes[id].clone();
        if unhandled_failure(state, &container) {
            omit_missing(state, id, template, "not started after a failure");
            settle_container(state, id);
            return;
        }
        state.nodes.get_mut(id).expect("node").group += 1;
    }
}

/// A container whose children are all final: failed when one failed
/// without its failure being handled, succeeded otherwise.
pub(super) fn settle_container(state: &mut RunState, id: &str) {
    let container = state.nodes[id].clone();
    if !all_final(state, &container.children) {
        return;
    }
    let failed = unhandled_failure(state, &container);
    let entry = state.nodes.get_mut(id).expect("node");
    if failed {
        entry.phase = NodePhase::Failed;
        if entry.message.is_empty() {
            entry.message = "a child step failed".into();
        }
    } else {
        entry.phase = NodePhase::Succeeded;
    }
}

/// An expansion is final when every item is: succeeded when none failed.
/// Its result is the JSON array of the item results.
pub(super) fn settle_expand(state: &mut RunState, id: &str) {
    let node = state.nodes[id].clone();
    if !all_final(state, &node.children) {
        return;
    }
    let children: Vec<&Node> = node
        .children
        .iter()
        .filter_map(|c| state.nodes.get(c))
        .collect();
    let failed = children
        .iter()
        .any(|n| matches!(n.phase, NodePhase::Failed | NodePhase::Errored));
    let results: Vec<serde_json::Value> = children
        .iter()
        .map(|n| {
            let text = n.result.clone().unwrap_or_default();
            serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text))
        })
        .collect();
    let entry = state.nodes.get_mut(id).expect("node");
    entry.result = Some(bound(&serde_json::Value::Array(results).to_string()));
    entry.phase = if failed {
        NodePhase::Failed
    } else {
        NodePhase::Succeeded
    };
}
