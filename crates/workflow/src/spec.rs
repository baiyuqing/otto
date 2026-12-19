//! The definition format: a subset of Argo Workflows' `Workflow` and
//! `WorkflowTemplate` YAML, with `agent`, `tool` and `suspend` leaf
//! templates in place of containers.
//!
//! Every struct denies unknown fields, so an Argo field Otto does not
//! implement (`container`, `script`, `artifacts`, ...) is an error rather
//! than silently ignored. Semantic checks are in [`crate::validate`].

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

/// The largest definition file accepted, in bytes.
pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Workflow,
    WorkflowTemplate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Document {
    pub api_version: String,
    pub kind: Kind,
    pub metadata: Metadata,
    pub spec: Spec,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Metadata {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spec {
    /// The template a run starts from. Required for a `Workflow`; optional
    /// for a `WorkflowTemplate`, which may only provide templates.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub entrypoint: String,
    #[serde(default, skip_serializing_if = "Arguments::is_empty")]
    pub arguments: Arguments,
    pub templates: Vec<Template>,
    /// The most leaf steps of one run that run at the same time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallelism: Option<u32>,
    /// The longest a run may take, from its start to its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_deadline_seconds: Option<u64>,
    /// A template run once after the entrypoint finishes, whatever its
    /// status. `{{workflow.status}}` is available to it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on_exit: String,
    /// The default retry strategy of every leaf template without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_strategy: Option<RetryStrategy>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Arguments {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
}

impl Arguments {
    pub fn is_empty(&self) -> bool {
        self.parameters.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Parameter {
    pub name: String,
    #[serde(
        default,
        deserialize_with = "scalar",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<String>,
    #[serde(
        default,
        deserialize_with = "scalar",
        skip_serializing_if = "Option::is_none"
    )]
    pub default: Option<String>,
    /// The allowed values; empty allows any value.
    #[serde(
        default,
        rename = "enum",
        deserialize_with = "scalars",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub allowed: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Template {
    pub name: String,
    #[serde(default, skip_serializing_if = "Inputs::is_empty")]
    pub inputs: Inputs,
    #[serde(default, skip_serializing_if = "Outputs::is_empty")]
    pub outputs: Outputs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspend: Option<Suspend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dag: Option<Dag>,
    /// Groups of steps: the groups run in order, the steps of one group at
    /// the same time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<Vec<WorkflowStep>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_strategy: Option<RetryStrategy>,
    /// The longest one attempt of a leaf template may take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<String>,
    /// The most child steps of this `dag` or `steps` template that run at
    /// the same time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallelism: Option<u32>,
}

impl Template {
    pub fn is_leaf(&self) -> bool {
        self.agent.is_some() || self.tool.is_some() || self.suspend.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Inputs {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
}

impl Inputs {
    pub fn is_empty(&self) -> bool {
        self.parameters.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Outputs {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<OutputParameter>,
}

impl Outputs {
    pub fn is_empty(&self) -> bool {
        self.parameters.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputParameter {
    pub name: String,
    pub value_from: ValueFrom,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValueFrom {
    /// A dotted path into the step result parsed as JSON, such as
    /// `$.items.0.id` or `id`. A string value is used as is; any other
    /// value as compact JSON.
    pub json_path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentTemplate {
    /// An `AGENT.md` definition name; empty runs the default sub-agent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub prompt: String,
    /// A provider model id; empty uses the definition's or the session's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolTemplate {
    /// A registered Otto tool, such as `bash`, `web_fetch` or
    /// `mcp__<server>__<tool>`.
    pub name: String,
    /// The tool arguments. `{{...}}` is substituted inside string values
    /// only, so a substituted value can never change the JSON structure.
    #[serde(default = "empty_object")]
    pub arguments: serde_json::Value,
}

fn empty_object() -> serde_json::Value {
    serde_json::Value::Object(Default::default())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Suspend {
    /// Resume automatically after this long. Without it the step waits for
    /// an approve or reject decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    /// The question shown to the person who decides.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Dag {
    pub tasks: Vec<DagTask>,
    /// Stop scheduling new tasks after an unhandled failure. Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_fast: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DagTask {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_ref: Option<TemplateRef>,
    #[serde(default, skip_serializing_if = "Arguments::is_empty")]
    pub arguments: Arguments,
    /// Tasks that must succeed (or be skipped) first; `a, b` means
    /// `depends: "a && b"`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub depends: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub when: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_items: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub with_param: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_on: Option<ContinueOn>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowStep {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_ref: Option<TemplateRef>,
    #[serde(default, skip_serializing_if = "Arguments::is_empty")]
    pub arguments: Arguments,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub when: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_items: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub with_param: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_on: Option<ContinueOn>,
}

/// One child of a `dag` or `steps` template, viewed the same way.
pub struct Call<'a> {
    pub name: &'a str,
    pub template: &'a str,
    pub template_ref: Option<&'a TemplateRef>,
    pub arguments: &'a Arguments,
    pub when: &'a str,
    pub with_items: Option<&'a Vec<serde_json::Value>>,
    pub with_param: &'a str,
    pub continue_on_failed: bool,
}

impl DagTask {
    pub fn call(&self) -> Call<'_> {
        Call {
            name: &self.name,
            template: &self.template,
            template_ref: self.template_ref.as_ref(),
            arguments: &self.arguments,
            when: &self.when,
            with_items: self.with_items.as_ref(),
            with_param: &self.with_param,
            continue_on_failed: self.continue_on.as_ref().is_some_and(|c| c.failed),
        }
    }

    /// The effective `depends` expression: `depends`, or the
    /// `dependencies` list joined with `&&`, or empty.
    pub fn depends_expression(&self) -> String {
        if !self.depends.trim().is_empty() {
            self.depends.clone()
        } else {
            self.dependencies.join(" && ")
        }
    }
}

impl WorkflowStep {
    pub fn call(&self) -> Call<'_> {
        Call {
            name: &self.name,
            template: &self.template,
            template_ref: self.template_ref.as_ref(),
            arguments: &self.arguments,
            when: &self.when,
            with_items: self.with_items.as_ref(),
            with_param: &self.with_param,
            continue_on_failed: self.continue_on.as_ref().is_some_and(|c| c.failed),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemplateRef {
    /// The `WorkflowTemplate`'s `metadata.name`.
    pub name: String,
    /// The template inside it.
    pub template: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContinueOn {
    #[serde(default)]
    pub failed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetryStrategy {
    /// Retries after the first attempt. Default 0.
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub retry_policy: RetryPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff: Option<Backoff>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RetryPolicy {
    /// Retry every failure.
    Always,
    /// Retry a failure the step reported (the tool or agent ran and failed).
    OnFailure,
    /// Retry an error: a timeout, a transport failure or a lost process.
    OnError,
    /// Retry only transient failures: timeouts, connection errors, rate
    /// limits and server errors. The default.
    #[default]
    OnTransientError,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Backoff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub factor: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duration: Option<String>,
}

/// Parses one YAML document. Size, syntax and unknown fields are checked
/// here; everything else in [`crate::validate::validate`].
pub fn parse(text: &str) -> Result<Document, String> {
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(format!(
            "workflow definition is larger than {} KiB",
            MAX_DOCUMENT_BYTES / 1024
        ));
    }
    serde_norway::from_str(text).map_err(|error| format!("invalid workflow YAML: {error}"))
}

/// Accepts a string, number or boolean and keeps its text, the way Argo
/// treats parameter values.
fn scalar<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    value.map(scalar_text::<D::Error>).transpose()
}

fn scalars<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Vec::<serde_json::Value>::deserialize(deserializer)?
        .into_iter()
        .map(scalar_text::<D::Error>)
        .collect()
}

fn scalar_text<E: serde::de::Error>(value: serde_json::Value) -> Result<String, E> {
    match value {
        serde_json::Value::String(text) => Ok(text),
        serde_json::Value::Number(number) => Ok(number.to_string()),
        serde_json::Value::Bool(flag) => Ok(flag.to_string()),
        _ => Err(E::custom(
            "a parameter value must be a string, number or boolean",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_dag_workflow_and_rejects_unknown_fields() {
        let document = parse(
            r#"
apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: demo }
spec:
  entrypoint: main
  arguments: { parameters: [{ name: n, value: 3 }] }
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: echo }
      - { name: b, template: echo, depends: "a.Succeeded" }
  - name: echo
    tool: { name: bash, arguments: { command: "echo hi" } }
"#,
        )
        .unwrap();
        assert_eq!(
            document.spec.arguments.parameters[0].value.as_deref(),
            Some("3")
        );
        assert_eq!(document.spec.templates.len(), 2);

        let error = parse(
            r#"
apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: demo }
spec:
  entrypoint: main
  templates:
  - name: main
    container: { image: alpine }
"#,
        )
        .unwrap_err();
        assert!(error.contains("container"), "{error}");
    }
}

#[cfg(test)]
mod spec_tests;
