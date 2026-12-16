//! Tool schema regression pins.
//!
//! `testdata/tool_definitions.jsonl` holds one JSON object per tool, in the
//! encoding the provider wire format produces. Both sides are parsed before
//! they are compared, so only the decoded schema has to match, not the bytes.
//! A schema change is deliberate: edit the matching line in the same commit.

use std::collections::BTreeMap;

use otto_core::memory::Operation;
use otto_core::model::ToolDefinition;
use otto_file_tools::edit::edit_definition;
use otto_file_tools::read::read_definition;
use otto_file_tools::write::write_definition;
use otto_memory::tool::service_definition;
use otto_model_tools::list_models_definition;
use otto_shell_tool::bash::bash_definition;
use otto_skill::tool::skill_definition;
use otto_subagent::tools::tool_definitions as agent_tool_definitions;
use otto_tool::Tool;
use otto_web_tools::{fetch_definition, search_definition};

const RECORDED_DEFINITIONS: &str = include_str!("testdata/tool_definitions.jsonl");

/// Parses the golden file into a name-keyed map of recorded schemas.
fn recorded_definitions() -> BTreeMap<String, serde_json::Value> {
    RECORDED_DEFINITIONS
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let value: serde_json::Value =
                serde_json::from_str(line).expect("the golden file holds one JSON object per line");
            let name = value["name"]
                .as_str()
                .expect("every definition carries a name")
                .to_string();
            (name, value)
        })
        .collect()
}

/// Re-encodes a Rust definition the way the provider wire format does.
fn rust_definition(definition: &ToolDefinition) -> serde_json::Value {
    serde_json::to_value(definition).expect("a definition serializes")
}

#[test]
fn every_tool_schema_matches_the_recorded_schema() {
    let recorded = recorded_definitions();
    let mut rust = vec![
        otto_controller::otto_tool::approval_definition(false),
        otto_controller::otto_tool::approval_definition(true),
        otto_controller::otto_tool::Queue(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            false,
        )))
        .definition(),
        read_definition(),
        write_definition(),
        edit_definition(),
        skill_definition(),
        bash_definition(),
        service_definition(Operation::Recall),
        service_definition(Operation::Remember),
        service_definition(Operation::Forget),
        list_models_definition(),
        fetch_definition(),
        search_definition(),
    ];
    rust.extend(agent_tool_definitions());
    let workflow = otto_workflow::tools::Context {
        service: None,
        workspace: String::new(),
        wake: std::sync::Arc::default(),
    };
    rust.extend(
        otto_workflow::tools::tools(&workflow)
            .iter()
            .map(|tool| tool.definition()),
    );
    for definition in &rust {
        let expected = recorded
            .get(&definition.name)
            .unwrap_or_else(|| panic!("no schema recorded for {}", definition.name));
        assert_eq!(
            &rust_definition(definition),
            expected,
            "schema mismatch for {}",
            definition.name
        );
    }
    let covered: BTreeMap<&str, ()> = rust
        .iter()
        .map(|definition| (definition.name.as_str(), ()))
        .collect();
    for name in recorded.keys() {
        assert!(
            covered.contains_key(name.as_str()),
            "no tool advertises the recorded schema for {name}"
        );
    }
}
