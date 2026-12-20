//! `boundary_secret_values` completeness and the tool-definition part of
//! `fields_unchanged`.

use super::*;
use otto_redact::urlprivacy::url_secret_forms;

fn inputs<'a>(
    sandbox_secrets: &'a [String],
    config: &'a File,
    environment: &'a HashMap<String, String>,
    overrides_base_url: &'a str,
) -> BoundaryInputs<'a> {
    BoundaryInputs {
        sandbox_secrets,
        sandbox_secrets_complete: true,
        config,
        environment,
        overrides_base_url,
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

/// Complete sandbox secrets are collected first and the collection goes on to
/// `OTTO_API_KEY` and its value.
#[test]
fn complete_sandbox_secrets_are_followed_by_the_api_key() {
    let sandbox_secrets = strings(&["fixture-sandbox-secret"]);
    let config = File::default();
    let environment = HashMap::from([("OTTO_API_KEY".to_string(), "sk-fixture".to_string())]);
    assert_eq!(
        boundary_secret_values(&inputs(&sandbox_secrets, &config, &environment, ""), None),
        (
            strings(&["fixture-sandbox-secret", "OTTO_API_KEY", "sk-fixture"]),
            true
        )
    );
}

/// A plugin credential variable contributes its name and value, and the
/// collection goes on to the `--base-url` override.
#[test]
fn plugin_credential_variables_are_followed_by_the_base_url_override() {
    let mut config = File::default();
    config.plugins.bindings.insert(
        "fixture-plugin".into(),
        otto_config::PluginBindings {
            env: Some([("TOKEN".to_string(), "${PACKAGE_BOUND_VAR}".to_string())].into()),
            ..Default::default()
        },
    );
    let environment = HashMap::from([(
        "PACKAGE_BOUND_VAR".to_string(),
        "fixture-bound-value".to_string(),
    )]);
    assert_eq!(
        boundary_secret_values(
            &inputs(&[], &config, &environment, "https://gw.example.com/v1"),
            None
        ),
        (
            strings(&[
                "https://gw.example.com/v1",
                "fixture-bound-value",
                "PACKAGE_BOUND_VAR",
                "OTTO_API_KEY",
            ]),
            true
        )
    );
}

/// A URL whose userinfo extraction is ambiguous (the authority is empty and
/// the credential-like text follows in the path) still parses, so its forms
/// are collected, but the set is not provably complete.
#[test]
fn an_ambiguous_base_url_that_parses_is_incomplete() {
    let url = "https:///raw%20user:raw%2Fpass@example.test/path";
    let forms = url_secret_forms(url);
    assert!(!forms.raw_complete);
    assert_eq!(forms.parsed, Some(Vec::new()));

    let config = File::default();
    let environment = HashMap::new();
    let (values, complete) = boundary_secret_values(&inputs(&[], &config, &environment, url), None);
    assert!(!complete, "{values:?}");
    for expected in [url, "raw%20user:raw%2Fpass", "raw user:raw/pass"] {
        assert!(values.iter().any(|value| value == expected), "{values:?}");
    }
    assert!(
        !secret_redactor(&inputs(&[], &config, &environment, url), None).allows_dynamic_content()
    );
}

#[test]
fn an_unambiguous_base_url_is_complete() {
    let config = File::default();
    let environment = HashMap::new();
    let url = "https://user:pass@gw.example.com/v1";
    let (_, complete) = boundary_secret_values(&inputs(&[], &config, &environment, url), None);
    assert!(complete);
}

fn definition(name: &str, description: &str, parameters: Option<&str>) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        parameters: parameters.map(|schema| {
            serde_json::value::RawValue::from_string(schema.to_string()).expect("schema")
        }),
    }
}

fn definitions_unchanged(definitions: &[ToolDefinition]) -> bool {
    let redactor = Redactor::with_completeness(&strings(&["fixture-secret"]), true);
    fields_unchanged(
        &redactor,
        None,
        &FixedText {
            definitions: Some(definitions),
            ..FixedText::default()
        },
    )
}

#[test]
fn a_secret_in_a_tool_name_or_description_closes_the_boundary() {
    assert!(definitions_unchanged(&[definition(
        "read",
        "Reads a file",
        None
    )]));
    assert!(!definitions_unchanged(&[definition(
        "read",
        "Reads fixture-secret files",
        None
    )]));
    assert!(!definitions_unchanged(&[definition(
        "fixture-secret",
        "Reads a file",
        None
    )]));
}

/// Schema strings are checked wherever they occur: as object values, inside
/// arrays and at the top level.
#[test]
fn a_secret_in_a_schema_string_or_array_closes_the_boundary() {
    for schema in [
        r#"{"type":"fixture-secret"}"#,
        r#"{"enum":["safe","fixture-secret"]}"#,
        r#"["fixture-secret"]"#,
        r#""fixture-secret""#,
        r#"{"properties":{"path":{"items":[{"default":"fixture-secret"}]}}}"#,
    ] {
        assert!(
            !definitions_unchanged(&[definition("read", "Reads a file", Some(schema))]),
            "{schema}"
        );
    }
    for schema in [
        r#"{"type":"string","enum":["safe",1,true,null]}"#,
        r#"["safe"]"#,
        r#"{"properties":{"path":{"type":"string"}}}"#,
    ] {
        assert!(
            definitions_unchanged(&[definition("read", "Reads a file", Some(schema))]),
            "{schema}"
        );
    }
}
