//! Semantic validation of a definition, done completely before a run is
//! stored, so a run never starts from a definition that cannot finish.

use crate::expr;
use crate::spec::{Call, Document, Kind, Parameter, RetryStrategy, Template};
use crate::template;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_TEMPLATES: usize = 200;
pub const MAX_CHILDREN: usize = 200;
pub const MAX_ITEMS: usize = 1000;
pub const MAX_RETRY_LIMIT: u32 = 20;
pub const MAX_CALL_DEPTH: usize = 16;
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;

/// A definition and the `WorkflowTemplate`s its `templateRef`s name,
/// snapshotted together when a run is submitted.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bundle {
    pub document: Document,
    #[serde(default)]
    pub refs: BTreeMap<String, Document>,
}

/// Which document a template lives in: `None` for the run's own document,
/// or a `WorkflowTemplate` name.
pub type Scope = Option<String>;

impl Bundle {
    pub fn document(&self, scope: &Scope) -> Option<&Document> {
        match scope {
            None => Some(&self.document),
            Some(name) => self.refs.get(name),
        }
    }

    pub fn template(&self, scope: &Scope, name: &str) -> Option<&Template> {
        self.document(scope)?
            .spec
            .templates
            .iter()
            .find(|t| t.name == name)
    }

    /// The template a child call runs and the scope it lives in.
    pub fn resolve_call(&self, scope: &Scope, call: &Call<'_>) -> Option<(Scope, &Template)> {
        match call.template_ref {
            Some(reference) => {
                let target = Some(reference.name.clone());
                Some((target.clone(), self.template(&target, &reference.template)?))
            }
            None => Some((scope.clone(), self.template(scope, call.template)?)),
        }
    }
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// Validates a bundle. A `WorkflowTemplate` document is validated as a
/// library: every template, without an entrypoint requirement.
pub fn validate(bundle: &Bundle) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    check_document(bundle, &None, &mut errors);
    for name in bundle.refs.keys() {
        check_document(bundle, &Some(name.clone()), &mut errors);
    }
    let doc = &bundle.document;
    if doc.kind == Kind::Workflow {
        if doc.spec.entrypoint.is_empty() {
            errors.push("spec.entrypoint is required".into());
        } else if bundle.template(&None, &doc.spec.entrypoint).is_none() {
            errors.push(format!(
                "spec.entrypoint {:?} names no template",
                doc.spec.entrypoint
            ));
        }
        for parameter in &doc.spec.arguments.parameters {
            check_parameter("spec.arguments", parameter, &mut errors);
        }
        if !doc.spec.on_exit.is_empty() && bundle.template(&None, &doc.spec.on_exit).is_none() {
            errors.push(format!(
                "spec.onExit {:?} names no template",
                doc.spec.on_exit
            ));
        }
        // Recursion: every reachable call chain must be finite.
        let mut roots = vec![doc.spec.entrypoint.clone()];
        if !doc.spec.on_exit.is_empty() {
            roots.push(doc.spec.on_exit.clone());
        }
        for root in roots {
            if bundle.template(&None, &root).is_some() {
                check_depth(bundle, &None, &root, &mut Vec::new(), &mut errors);
            }
        }
    }
    if let Some(deadline) = doc.spec.active_deadline_seconds
        && (deadline == 0 || deadline > crate::duration::MAX.as_secs())
    {
        errors.push("spec.activeDeadlineSeconds must be between 1 s and 7 days".into());
    }
    if doc.spec.parallelism == Some(0) {
        errors.push("spec.parallelism must be at least 1".into());
    }
    if let Some(retry) = &doc.spec.retry_strategy {
        check_retry("spec.retryStrategy", retry, &mut errors);
    }
    errors.sort();
    errors.dedup();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn check_document(bundle: &Bundle, scope: &Scope, errors: &mut Vec<String>) {
    let Some(doc) = bundle.document(scope) else {
        return;
    };
    let at = match scope {
        None => String::new(),
        Some(name) => format!("WorkflowTemplate {name}: "),
    };
    if doc.api_version != crate::API_VERSION {
        errors.push(format!(
            "{at}apiVersion must be {:?}, not {:?}",
            crate::API_VERSION,
            doc.api_version
        ));
    }
    if scope.is_some() && doc.kind != Kind::WorkflowTemplate {
        errors.push(format!("{at}templateRef must name a WorkflowTemplate"));
    }
    if !valid_name(&doc.metadata.name) {
        errors.push(format!(
            "{at}metadata.name {:?} must be 1-63 letters, digits, '-' or '_'",
            doc.metadata.name
        ));
    }
    if doc.spec.templates.is_empty() {
        errors.push(format!("{at}spec.templates is empty"));
    }
    if doc.spec.templates.len() > MAX_TEMPLATES {
        errors.push(format!("{at}more than {MAX_TEMPLATES} templates"));
    }
    let mut names = BTreeSet::new();
    for template in &doc.spec.templates {
        if !valid_name(&template.name) {
            errors.push(format!("{at}template name {:?} is invalid", template.name));
        }
        if !names.insert(template.name.as_str()) {
            errors.push(format!("{at}template {:?} is defined twice", template.name));
        }
        check_template(
            bundle,
            scope,
            &format!("{at}template {}", template.name),
            template,
            errors,
        );
    }
}

fn check_template(
    bundle: &Bundle,
    scope: &Scope,
    at: &str,
    template: &Template,
    errors: &mut Vec<String>,
) {
    let kinds = [
        template.agent.is_some(),
        template.tool.is_some(),
        template.suspend.is_some(),
        template.dag.is_some(),
        template.steps.is_some(),
    ]
    .iter()
    .filter(|set| **set)
    .count();
    if kinds != 1 {
        errors.push(format!(
            "{at}: set exactly one of agent, tool, suspend, dag or steps"
        ));
    }
    for parameter in &template.inputs.parameters {
        check_parameter(&format!("{at} inputs"), parameter, errors);
    }
    let mut text = |what: &str, value: &str| {
        if let Err(error) = template::check(value) {
            errors.push(format!("{at} {what}: {error}"));
        }
    };
    if let Some(agent) = &template.agent {
        text("agent.prompt", &agent.prompt);
        if agent.prompt.trim().is_empty() {
            errors.push(format!("{at}: agent.prompt is empty"));
        }
        if agent.prompt.len() > MAX_PROMPT_BYTES {
            errors.push(format!("{at}: agent.prompt is larger than 64 KiB"));
        }
        if !agent.name.is_empty() && !valid_name(&agent.name) {
            errors.push(format!("{at}: agent.name {:?} is invalid", agent.name));
        }
    }
    if let Some(tool) = &template.tool {
        if !valid_tool_name(&tool.name) {
            errors.push(format!("{at}: tool.name {:?} is invalid", tool.name));
        }
        if !tool.arguments.is_object() {
            errors.push(format!("{at}: tool.arguments must be a mapping"));
        }
        let mut strings = Vec::new();
        template::json_strings(&tool.arguments, &mut strings);
        for value in strings {
            if let Err(error) = template::check(&value) {
                errors.push(format!("{at} tool.arguments: {error}"));
            }
        }
        if serde_json::to_string(&tool.arguments).map_or(0, |s| s.len()) > MAX_PROMPT_BYTES {
            errors.push(format!("{at}: tool.arguments are larger than 64 KiB"));
        }
    }
    if let Some(suspend) = &template.suspend {
        if let Some(duration) = &suspend.duration
            && let Err(error) = crate::duration::parse(duration)
        {
            errors.push(format!("{at} suspend.duration: {error}"));
        }
        if let Err(error) = template::check(&suspend.prompt) {
            errors.push(format!("{at} suspend.prompt: {error}"));
        }
    }
    if let Some(timeout) = &template.timeout {
        if !template.is_leaf() || template.suspend.is_some() {
            errors.push(format!("{at}: timeout applies to agent and tool templates"));
        }
        if let Err(error) = crate::duration::parse(timeout) {
            errors.push(format!("{at} timeout: {error}"));
        }
    }
    if let Some(retry) = &template.retry_strategy {
        check_retry(&format!("{at} retryStrategy"), retry, errors);
        if template.agent.is_none() && template.tool.is_none() {
            errors.push(format!(
                "{at}: retryStrategy applies to agent and tool templates"
            ));
        }
    }
    if template.parallelism == Some(0) {
        errors.push(format!("{at}: parallelism must be at least 1"));
    }
    if template.parallelism.is_some() && template.is_leaf() {
        errors.push(format!(
            "{at}: parallelism applies to dag and steps templates"
        ));
    }
    for output in &template.outputs.parameters {
        if !valid_name(&output.name) || output.value_from.json_path.trim().is_empty() {
            errors.push(format!(
                "{at}: output parameter {:?} needs a name and valueFrom.jsonPath",
                output.name
            ));
        }
        if template.agent.is_none() && template.tool.is_none() {
            errors.push(format!(
                "{at}: output parameters apply to agent and tool templates"
            ));
        }
    }
    if let Some(dag) = &template.dag {
        let calls: Vec<Call<'_>> = dag.tasks.iter().map(|t| t.call()).collect();
        check_calls(bundle, scope, at, &calls, errors);
        let names: BTreeSet<&str> = dag.tasks.iter().map(|t| t.name.as_str()).collect();
        let mut edges: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for task in &dag.tasks {
            if !task.depends.trim().is_empty() && !task.dependencies.is_empty() {
                errors.push(format!(
                    "{at} task {}: use depends or dependencies, not both",
                    task.name
                ));
            }
            let source = task.depends_expression();
            if source.trim().is_empty() {
                edges.insert(&task.name, BTreeSet::new());
                continue;
            }
            match expr::parse(&source).and_then(|e| expr::depends_tasks(&e)) {
                Ok(deps) => {
                    for dep in &deps {
                        if !names.contains(dep.as_str()) {
                            errors.push(format!(
                                "{at} task {}: depends names unknown task {dep:?}",
                                task.name
                            ));
                        }
                    }
                    edges.insert(&task.name, deps);
                }
                Err(error) => errors.push(format!("{at} task {} depends: {error}", task.name)),
            }
        }
        if let Some(cycle) = find_cycle(&edges) {
            errors.push(format!("{at}: dependency cycle through task {cycle:?}"));
        }
    }
    if let Some(groups) = &template.steps {
        if groups.is_empty() || groups.iter().any(Vec::is_empty) {
            errors.push(format!("{at}: steps groups must not be empty"));
        }
        let calls: Vec<Call<'_>> = groups.iter().flatten().map(|s| s.call()).collect();
        check_calls(bundle, scope, at, &calls, errors);
    }
}

fn check_calls(
    bundle: &Bundle,
    scope: &Scope,
    at: &str,
    calls: &[Call<'_>],
    errors: &mut Vec<String>,
) {
    if calls.len() > MAX_CHILDREN {
        errors.push(format!("{at}: more than {MAX_CHILDREN} children"));
    }
    let mut seen = BTreeSet::new();
    for call in calls {
        let at = format!("{at} child {}", call.name);
        if !valid_name(call.name) {
            errors.push(format!("{at}: name is invalid"));
        }
        if !seen.insert(call.name) {
            errors.push(format!("{at}: name is used twice"));
        }
        match (call.template.is_empty(), call.template_ref) {
            (false, Some(_)) | (true, None) => {
                errors.push(format!("{at}: set exactly one of template or templateRef"));
            }
            _ => {}
        }
        let target = bundle.resolve_call(scope, call);
        match &target {
            None => errors.push(format!("{at}: names no known template")),
            Some((_, template)) => {
                let declared: BTreeSet<&str> = template
                    .inputs
                    .parameters
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect();
                let given: BTreeSet<&str> = call
                    .arguments
                    .parameters
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect();
                for name in given.difference(&declared) {
                    errors.push(format!(
                        "{at}: argument {name:?} is not an input of the template"
                    ));
                }
                for parameter in &template.inputs.parameters {
                    if parameter.value.is_none()
                        && parameter.default.is_none()
                        && !given.contains(parameter.name.as_str())
                    {
                        errors.push(format!("{at}: input {:?} is required", parameter.name));
                    }
                }
            }
        }
        for parameter in &call.arguments.parameters {
            match &parameter.value {
                Some(value) => {
                    if let Err(error) = template::check(value) {
                        errors.push(format!("{at} argument {}: {error}", parameter.name));
                    }
                }
                None => errors.push(format!("{at}: argument {:?} has no value", parameter.name)),
            }
        }
        if !call.when.trim().is_empty() {
            match expr::parse(call.when) {
                Ok(_) => {
                    if let Err(error) = template::check(call.when) {
                        errors.push(format!("{at} when: {error}"));
                    }
                }
                Err(error) => errors.push(format!("{at} when: {error}")),
            }
        }
        if call.with_items.is_some() && !call.with_param.is_empty() {
            errors.push(format!("{at}: use withItems or withParam, not both"));
        }
        if let Some(items) = call.with_items
            && items.len() > MAX_ITEMS
        {
            errors.push(format!("{at}: more than {MAX_ITEMS} items"));
        }
        if !call.with_param.is_empty()
            && let Err(error) = template::check(call.with_param)
        {
            errors.push(format!("{at} withParam: {error}"));
        }
    }
}

fn check_parameter(at: &str, parameter: &Parameter, errors: &mut Vec<String>) {
    if !valid_name(&parameter.name) {
        errors.push(format!(
            "{at}: parameter name {:?} is invalid",
            parameter.name
        ));
    }
    let value = parameter.value.as_ref().or(parameter.default.as_ref());
    if let Some(value) = value
        && !parameter.allowed.is_empty()
        && !value.contains("{{")
        && !parameter.allowed.contains(value)
    {
        errors.push(format!(
            "{at}: parameter {:?} value is not one of its enum",
            parameter.name
        ));
    }
}

fn check_retry(at: &str, retry: &RetryStrategy, errors: &mut Vec<String>) {
    if retry.limit > MAX_RETRY_LIMIT {
        errors.push(format!("{at}: limit is above {MAX_RETRY_LIMIT}"));
    }
    if let Some(backoff) = &retry.backoff {
        for duration in [&backoff.duration, &backoff.max_duration]
            .into_iter()
            .flatten()
        {
            if let Err(error) = crate::duration::parse(duration) {
                errors.push(format!("{at} backoff: {error}"));
            }
        }
        if let Some(factor) = backoff.factor
            && !(1..=10).contains(&factor)
        {
            errors.push(format!("{at} backoff: factor must be 1 to 10"));
        }
    }
}

fn check_depth(
    bundle: &Bundle,
    scope: &Scope,
    name: &str,
    stack: &mut Vec<(Scope, String)>,
    errors: &mut Vec<String>,
) {
    let key = (scope.clone(), name.to_string());
    if stack.contains(&key) {
        errors.push(format!("template {name:?} calls itself"));
        return;
    }
    if stack.len() >= MAX_CALL_DEPTH {
        errors.push(format!("templates nest deeper than {MAX_CALL_DEPTH}"));
        return;
    }
    let Some(template) = bundle.template(scope, name) else {
        return;
    };
    stack.push(key);
    let calls: Vec<Call<'_>> = match (&template.dag, &template.steps) {
        (Some(dag), _) => dag.tasks.iter().map(|t| t.call()).collect(),
        (_, Some(groups)) => groups.iter().flatten().map(|s| s.call()).collect(),
        _ => Vec::new(),
    };
    for call in &calls {
        if let Some((target_scope, target)) = bundle.resolve_call(scope, call) {
            let target_name = target.name.clone();
            check_depth(bundle, &target_scope, &target_name, stack, errors);
        }
    }
    stack.pop();
}

fn find_cycle(edges: &BTreeMap<&str, BTreeSet<String>>) -> Option<String> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Visiting,
        Done,
    }
    fn visit(
        node: &str,
        edges: &BTreeMap<&str, BTreeSet<String>>,
        marks: &mut BTreeMap<String, Mark>,
    ) -> Option<String> {
        match marks.get(node) {
            Some(Mark::Visiting) => return Some(node.to_string()),
            Some(Mark::Done) => return None,
            None => {}
        }
        marks.insert(node.to_string(), Mark::Visiting);
        for next in edges.get(node).into_iter().flatten() {
            if let Some(cycle) = visit(next, edges, marks) {
                return Some(cycle);
            }
        }
        marks.insert(node.to_string(), Mark::Done);
        None
    }
    let mut marks = BTreeMap::new();
    edges.keys().find_map(|node| visit(node, edges, &mut marks))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(yaml: &str) -> Bundle {
        Bundle {
            document: crate::spec::parse(yaml).unwrap(),
            refs: BTreeMap::new(),
        }
    }

    const HEAD: &str = "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: t }\n";

    #[test]
    fn accepts_a_valid_dag() {
        let b = bundle(&format!(
            "{HEAD}spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - {{ name: a, template: work, arguments: {{ parameters: [{{ name: x, value: '{{{{item}}}}' }}] }}, withItems: [1, 2] }}
      - {{ name: b, template: work, depends: a.Succeeded || a.Failed, arguments: {{ parameters: [{{ name: x, value: '{{{{tasks.a.outputs.result}}}}' }}] }} }}
  - name: work
    inputs: {{ parameters: [{{ name: x }}] }}
    tool: {{ name: bash, arguments: {{ command: 'echo {{{{inputs.parameters.x}}}}' }} }}
    retryStrategy: {{ limit: 2, backoff: {{ duration: 1s, factor: 2 }} }}
"
        ));
        validate(&b).unwrap();
    }

    #[test]
    fn reports_every_problem() {
        let b = bundle(&format!(
            "{HEAD}spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - {{ name: a, template: work, depends: b }}
      - {{ name: b, template: work, depends: a }}
      - {{ name: c, template: missing }}
      - {{ name: d, template: work, when: '{{{{secrets.x}}}} == 1' }}
  - name: work
    inputs: {{ parameters: [{{ name: x }}] }}
    agent: {{ prompt: '' }}
  - name: loop
    steps: [[{{ name: again, template: loop }}]]
"
        ));
        let errors = validate(&b).unwrap_err().join("\n");
        for needle in [
            "dependency cycle",
            "names no known template",
            "unknown variable",
            "input \"x\" is required",
            "agent.prompt is empty",
        ] {
            assert!(errors.contains(needle), "{needle} missing in:\n{errors}");
        }
    }

    #[test]
    fn rejects_self_recursion_reachable_from_the_entrypoint() {
        let b = bundle(&format!(
            "{HEAD}spec:
  entrypoint: loop
  templates:
  - name: loop
    steps: [[{{ name: again, template: loop }}]]
"
        ));
        assert!(
            validate(&b)
                .unwrap_err()
                .join("\n")
                .contains("calls itself")
        );
    }

    #[test]
    fn resolves_template_refs_against_snapshotted_templates() {
        let mut b = bundle(&format!(
            "{HEAD}spec:
  entrypoint: main
  templates:
  - name: main
    steps: [[{{ name: s, templateRef: {{ name: lib, template: hello }} }}]]
"
        ));
        assert!(validate(&b).is_err());
        b.refs.insert(
            "lib".into(),
            crate::spec::parse(
                "apiVersion: otto.dev/v1alpha1\nkind: WorkflowTemplate\nmetadata: { name: lib }\nspec:\n  templates:\n  - name: hello\n    suspend: {}\n",
            )
            .unwrap(),
        );
        validate(&b).unwrap();
    }
}

#[cfg(test)]
mod validate_tests;
