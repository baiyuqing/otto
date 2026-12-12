//! Tool schema regression pins.
//!
//! `testdata/tool_definitions.jsonl` holds one JSON object per tool, in the
//! encoding the provider wire format produces. Both sides are parsed before
//! they are compared, so only the decoded schema has to match, not the bytes.
//! A schema change is deliberate: edit the matching line in the same commit.

use std::collections::BTreeMap;

use otto_core::memory::Operation;
use otto_core::model::ToolDefinition;
use otto_runtime::runtime::verification::verification_definition;
use otto_runtime::subagent::tools::tool_definitions as agent_tool_definitions;
use otto_runtime::tool::Tool;
use otto_runtime::tool::bash::process_definition;
use otto_runtime::tool::edit::edit_definition;
use otto_runtime::tool::memory_service::service_definition;
use otto_runtime::tool::models::list_models_definition;
use otto_runtime::tool::read::read_definition;
use otto_runtime::tool::skill::skill_definition;
use otto_runtime::tool::web::{fetch_definition, search_definition};
use otto_runtime::tool::write::write_definition;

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
        otto_runtime::tool::otto::approval_definition(false),
        otto_runtime::tool::otto::approval_definition(true),
        otto_runtime::tool::otto::Queue(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            false,
        )))
        .definition(),
        read_definition(),
        write_definition(),
        edit_definition(),
        skill_definition(),
        process_definition(),
        service_definition(Operation::Recall),
        service_definition(Operation::Remember),
        service_definition(Operation::Forget),
        list_models_definition(),
        verification_definition(),
        fetch_definition(),
        search_definition(),
    ];
    rust.extend(agent_tool_definitions());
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
