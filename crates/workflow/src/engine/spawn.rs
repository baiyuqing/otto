//! Creating child nodes: `when`, item expansion and argument rendering.

use super::*;

/// Creates the node of one child call of `parent_id`: evaluates `when`,
/// expands `withItems`/`withParam`, and renders the call's arguments.
/// Rendering errors fail the child, never the engine.
pub(super) fn spawn(
    state: &mut RunState,
    bundle: &Bundle,
    workflow_name: &str,
    parent_id: &str,
    call: &Call<'_>,
    failure_handled: bool,
) {
    let parent = state.nodes[parent_id].clone();
    let id = format!("{parent_id}.{}", call.name);
    let resolved = bundle.resolve_call(&parent.scope, call);
    let (scope, template_name) = match &resolved {
        Some((scope, template)) => (scope.clone(), template.name.clone()),
        None => (parent.scope.clone(), call.template.to_string()),
    };
    let mut node = blank(
        &id,
        call.name,
        Some(parent_id),
        scope.clone(),
        &template_name,
    );
    node.failure_handled = failure_handled;
    let ctx = Ctx {
        state,
        workflow_name,
        inputs: &parent.inputs,
        siblings: Some(&parent),
        item: parent.item.as_ref(),
        attempt: None,
    };
    let outcome: Result<(), String> = (|| {
        let (_, template) = resolved.as_ref().ok_or("unknown template")?;
        node.kind = kind_of(template);
        if !call.when.trim().is_empty() {
            let expression = expr::parse(call.when)?;
            if !expr::eval_when(&expression, &mut |text| ctx.render(text))? {
                node.phase = NodePhase::Skipped;
                node.message = "when is false".into();
                return Ok(());
            }
        }
        let items = match (call.with_items, call.with_param) {
            (Some(items), _) => Some(items.clone()),
            (None, param) if !param.is_empty() => {
                let text = ctx.render(param)?;
                match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(serde_json::Value::Array(items)) => Some(items),
                    _ => return Err(format!("withParam is not a JSON list: {}", bound(&text))),
                }
            }
            _ => None,
        };
        if let Some(items) = items {
            if items.len() > crate::validate::MAX_ITEMS {
                return Err("withParam has too many items".into());
            }
            node.kind = NodeKind::Expand;
            node.items = items;
            return Ok(());
        }
        node.inputs = render_arguments(&ctx, template, call, None)?;
        Ok(())
    })();
    if let Err(error) = outcome {
        fail_node(&mut node, error);
    }
    // An expansion creates one child per item, each rendered with its item.
    let mut item_nodes = Vec::new();
    if node.kind == NodeKind::Expand && !node.phase.is_final() {
        let template = resolved.as_ref().map(|(_, t)| *t);
        for (index, item) in node.items.iter().enumerate() {
            let child_id = format!("{id}({index})");
            let mut child = blank(
                &child_id,
                call.name,
                Some(&id),
                scope.clone(),
                &template_name,
            );
            child.item = Some(item.clone());
            child.failure_handled = failure_handled;
            match template {
                Some(template) => {
                    child.kind = kind_of(template);
                    match render_arguments(&ctx, template, call, Some(item)) {
                        Ok(inputs) => child.inputs = inputs,
                        Err(error) => fail_node(&mut child, error),
                    }
                }
                None => fail_node(&mut child, "unknown template".into()),
            }
            node.children.push(child_id);
            item_nodes.push(child);
        }
        if node.items.is_empty() {
            node.phase = NodePhase::Succeeded;
            node.result = Some("[]".into());
        }
    }
    for child in item_nodes {
        state.nodes.insert(child.id.clone(), child);
    }
    state.nodes.insert(id.clone(), node);
    state
        .nodes
        .get_mut(parent_id)
        .expect("parent")
        .children
        .push(id);
}

/// Renders a call's arguments, with `item` bound when given.
pub(super) fn render_arguments(
    ctx: &Ctx<'_>,
    template: &Template,
    call: &Call<'_>,
    item: Option<&serde_json::Value>,
) -> Result<BTreeMap<String, String>, String> {
    let ctx = Ctx {
        state: ctx.state,
        workflow_name: ctx.workflow_name,
        inputs: ctx.inputs,
        siblings: ctx.siblings,
        item: item.or(ctx.item),
        attempt: None,
    };
    let mut given = BTreeMap::new();
    for parameter in &call.arguments.parameters {
        let value = parameter.value.as_deref().unwrap_or_default();
        given.insert(parameter.name.clone(), ctx.render(value)?);
    }
    resolve_inputs(template, given)
}
