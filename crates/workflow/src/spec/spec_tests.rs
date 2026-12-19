//! Serialized form, size limit and scalar parameter values of `parse`.

use super::*;
use serde_json::json;

#[test]
fn empty_arguments_inputs_and_outputs_are_left_out_of_the_serialized_form() {
    let document = parse(
        r#"
apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: demo }
spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: echo }
    steps: [[{ name: s, template: echo }]]
  - name: echo
    tool: { name: bash }
"#,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&document).unwrap(),
        json!({
            "apiVersion": "otto.dev/v1alpha1",
            "kind": "Workflow",
            "metadata": { "name": "demo" },
            "spec": {
                "entrypoint": "main",
                "templates": [
                    {
                        "name": "main",
                        "dag": { "tasks": [{ "name": "a", "template": "echo" }] },
                        "steps": [[{ "name": "s", "template": "echo" }]]
                    },
                    { "name": "echo", "tool": { "name": "bash", "arguments": {} } }
                ]
            }
        })
    );
}

#[test]
fn set_arguments_inputs_and_outputs_are_serialized() {
    let document = parse(
        r#"
apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: demo }
spec:
  entrypoint: main
  arguments: { parameters: [{ name: n, value: "3" }] }
  templates:
  - name: main
    steps: [[{ name: s, template: echo, arguments: { parameters: [{ name: x, value: "1" }] } }]]
  - name: echo
    inputs: { parameters: [{ name: x }] }
    outputs: { parameters: [{ name: id, valueFrom: { jsonPath: "$.id" } }] }
    tool: { name: bash, arguments: { command: "echo hi" } }
"#,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&document).unwrap(),
        json!({
            "apiVersion": "otto.dev/v1alpha1",
            "kind": "Workflow",
            "metadata": { "name": "demo" },
            "spec": {
                "entrypoint": "main",
                "arguments": { "parameters": [{ "name": "n", "value": "3" }] },
                "templates": [
                    {
                        "name": "main",
                        "steps": [[{
                            "name": "s",
                            "template": "echo",
                            "arguments": { "parameters": [{ "name": "x", "value": "1" }] }
                        }]]
                    },
                    {
                        "name": "echo",
                        "inputs": { "parameters": [{ "name": "x" }] },
                        "outputs": { "parameters": [{ "name": "id", "valueFrom": { "jsonPath": "$.id" } }] },
                        "tool": { "name": "bash", "arguments": { "command": "echo hi" } }
                    }
                ]
            }
        })
    );
}

#[test]
fn a_tool_without_arguments_gets_an_empty_mapping() {
    let document = parse(
        "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: demo }\nspec:\n  entrypoint: main\n  templates:\n  - name: main\n    tool: { name: bash }\n",
    )
    .unwrap();
    assert_eq!(
        document.spec.templates[0].tool.as_ref().unwrap().arguments,
        json!({})
    );
}

#[test]
fn is_leaf_is_true_only_for_agent_tool_and_suspend_templates() {
    let leaf = |yaml: &str| serde_norway::from_str::<Template>(yaml).unwrap().is_leaf();
    assert!(leaf("{ name: a, agent: { prompt: p } }"));
    assert!(leaf("{ name: a, tool: { name: bash } }"));
    assert!(leaf("{ name: a, suspend: {} }"));
    assert!(!leaf("{ name: a, dag: { tasks: [] } }"));
    assert!(!leaf("{ name: a, steps: [] }"));
}

/// A valid definition padded with a YAML comment to exactly `length` bytes.
fn padded(length: usize) -> String {
    let mut text = String::from(
        "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: demo }\nspec:\n  entrypoint: main\n  templates:\n  - name: main\n    suspend: {}\n# ",
    );
    let fill = length - text.len() - 1;
    text.push_str(&"x".repeat(fill));
    text.push('\n');
    assert_eq!(text.len(), length);
    text
}

#[test]
fn accepts_a_definition_of_256_kib_and_rejects_one_byte_more() {
    assert_eq!(
        parse(&padded(MAX_DOCUMENT_BYTES)).unwrap().metadata.name,
        "demo"
    );
    assert_eq!(
        parse(&padded(MAX_DOCUMENT_BYTES + 1)).unwrap_err(),
        "workflow definition is larger than 256 KiB"
    );
}

#[test]
fn parameter_values_and_enums_keep_the_text_of_strings_numbers_and_booleans() {
    let parameter: Parameter =
        serde_norway::from_str("{ name: p, value: true, default: 2, enum: [a, 1, false, '0'] }")
            .unwrap();
    assert_eq!(
        parameter,
        Parameter {
            name: "p".into(),
            value: Some("true".into()),
            default: Some("2".into()),
            allowed: vec!["a".into(), "1".into(), "false".into(), "0".into()],
            description: String::new(),
        }
    );
    let error = serde_norway::from_str::<Parameter>("{ name: p, enum: [[a]] }").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("a parameter value must be a string, number or boolean"),
        "{error}"
    );
}
