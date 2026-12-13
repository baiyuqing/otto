//! Tests of the plain-text rendering of management replies.

use super::*;
use otto_extension::skill;
use std::path::Path;

fn contracted_skill(directory: &Path) -> skill::Skill {
    skill::Skill {
        name: "reviewer".to_string(),
        description: "reviews things".to_string(),
        contract: Some(skill::Contract {
            input: "a path".to_string(),
            output: "the result".to_string(),
        }),
        directory: directory.to_path_buf(),
        path: directory.join("SKILL.md"),
    }
}

#[test]
fn skill_list_line_keeps_the_name_and_contract_but_omits_the_description() {
    let dir = tempfile::tempdir().expect("tempdir");
    let skill = contracted_skill(dir.path());

    assert_eq!(skill_list_line(&skill), "\n- reviewer [contract]");
    assert!(!skill_list_line(&skill).contains(&skill.description));
}

#[test]
fn an_empty_server_list_reports_none_configured() {
    assert_eq!(format_mcp_report(&[]), "No MCP servers configured.");
}

#[test]
fn each_server_state_and_era_renders_its_own_line() {
    use otto_mcp::ServerStatus;

    let servers = vec![
        ServerStatus {
            name: "docs".to_string(),
            transport: "http",
            era: Some(Era::Modern),
            state: ServerState::Connected { tools: 3 },
        },
        ServerStatus {
            name: "legacy-tool".to_string(),
            transport: "http",
            era: Some(Era::Legacy("2025-11-25".to_string())),
            state: ServerState::NeedsLogin,
        },
        ServerStatus {
            name: "shell".to_string(),
            transport: "stdio",
            era: None,
            state: ServerState::Disabled,
        },
        ServerStatus {
            name: "broken".to_string(),
            transport: "stdio",
            era: None,
            state: ServerState::Failed("spawn failed: not found".to_string()),
        },
    ];

    assert_eq!(
        format_mcp_report(&servers),
        "MCP servers:\n\
             - docs: connected (3 tools) (http, modern)\n\
             - legacy-tool: needs login (http, legacy 2025-11-25)\n\
             - shell: disabled (stdio, -)\n\
             - broken: failed: spawn failed: not found (stdio, -)"
    );
}
