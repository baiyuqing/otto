use super::*;
use crate::context_report::{ContextItem, sections};
use otto_core::provider::Request;

fn section(kind: SectionKind, values: &[(&str, i64)]) -> ContextSection {
    ContextSection {
        kind,
        tokens: values.iter().map(|(_, n)| n).sum(),
        items: values
            .iter()
            .map(|(label, tokens)| ContextItem {
                label: (*label).into(),
                prompt_kind: match *label {
                    "Core instructions" => Some(PromptPartKind::CoreInstructions),
                    "Workspace instructions" => Some(PromptPartKind::WorkspaceInstructions),
                    "Capability context" => Some(PromptPartKind::CapabilityContext),
                    _ => None,
                },
                tokens: *tokens,
                text: "PRIVATE CONTENT".into(),
                position: Some(0),
            })
            .collect(),
    }
}

#[test]
fn aggregates_without_private_labels_and_ranks_bounded_schema_costs() {
    let sections = vec![
        section(
            SectionKind::SystemPrompt,
            &[
                ("Core instructions", 2),
                ("Workspace instructions", 3),
                ("Capability context", 5),
                ("private/path", 7),
            ],
        ),
        section(SectionKind::Tools, &[("private_builtin", 8), ("second", 1)]),
        section(
            SectionKind::McpTools,
            &[("private_server", 12), ("a", 6), ("b", 4), ("c", 3)],
        ),
    ];
    let before = sections.clone();
    let costs = ContextCostBreakdown::from_sections(&sections);
    assert_eq!(sections, before);
    assert_eq!(
        (
            costs.core_tokens,
            costs.workspace_tokens,
            costs.capability_tokens,
            costs.other_prompt_tokens
        ),
        (2, 3, 5, 7)
    );
    assert_eq!(
        costs.section_tokens,
        sections.iter().map(|s| s.tokens).sum::<i64>()
    );
    assert_eq!(
        costs
            .largest_tools
            .iter()
            .map(|t| t.tokens)
            .collect::<Vec<_>>(),
        vec![12, 8, 6, 4, 3]
    );
    let encoded = serde_json::to_string(&costs).unwrap();
    for private in [
        "PRIVATE CONTENT",
        "private/path",
        "private_builtin",
        "private_server",
    ] {
        assert!(!encoded.contains(private));
        assert!(!format!("{costs:?}").contains(private));
    }
}

#[test]
fn splitting_prompt_preserves_total_and_prefix_mismatch_is_unattributed() {
    let request = Request {
        system_prompt: "abcde".into(),
        ..Request::default()
    };
    let unsplit = sections(&request, &[], "");
    let split = sections(
        &request,
        &[
            (PromptPartKind::CoreInstructions, "a".into()),
            (PromptPartKind::CapabilityContext, "b".into()),
        ],
        "",
    );
    assert_eq!(split[0].tokens, unsplit[0].tokens);
    assert_eq!(
        split[0]
            .items
            .iter()
            .map(|i| i.text.as_str())
            .collect::<String>(),
        "abcde"
    );
    let mismatched = sections(
        &request,
        &[(PromptPartKind::WorkspaceInstructions, "private".into())],
        "",
    );
    let costs = ContextCostBreakdown::from_sections(&mismatched);
    assert_eq!(costs.workspace_tokens, 0);
    assert_eq!(costs.other_prompt_tokens, unsplit[0].tokens);
}

#[test]
fn typed_attribution_ignores_labels_and_distinguishes_the_environment_part() {
    let mut section = section(SectionKind::SystemPrompt, &[("Core instructions", 3)]);
    section.items[0].prompt_kind = None;
    assert_eq!(
        ContextCostBreakdown::from_sections(&[section.clone()]).other_prompt_tokens,
        3
    );
    section.items[0].prompt_kind = Some(PromptPartKind::Environment);
    section.items[0].label = "arbitrary private label".into();
    let cost = ContextCostBreakdown::from_sections(&[section]);
    assert_eq!(cost.workspace_tokens, 3);
    assert_eq!(cost.core_tokens, 0);
    assert_eq!(cost.capability_tokens, 0);
    assert_eq!(PromptPartKind::Environment.label(), "Environment");
}

#[test]
fn cumulative_estimates_preserve_rounding_for_unicode_empty_parts_and_suffixes() {
    for text in ["", "a", "ab", "abc", "abcd", "记忆🙂abc"] {
        let parts: Vec<_> = text
            .chars()
            .enumerate()
            .map(|(i, c)| {
                (
                    if i % 2 == 0 {
                        PromptPartKind::CoreInstructions
                    } else {
                        PromptPartKind::CapabilityContext
                    },
                    c.to_string(),
                )
            })
            .chain([(PromptPartKind::Skills, String::new())])
            .collect();
        for suffix in ["", "a", "记忆"] {
            let request = Request {
                system_prompt: format!("{text}{suffix}"),
                ..Request::default()
            };
            let split = sections(&request, &parts, "");
            let unsplit = sections(&request, &[], "");
            assert_eq!(split[0].tokens, unsplit[0].tokens);
            assert_eq!(
                split[0].items.iter().map(|i| i.tokens).sum::<i64>(),
                split[0].tokens
            );
            assert!(split[0].items.iter().all(|i| i.tokens >= 0));
            assert_eq!(
                split[0]
                    .items
                    .iter()
                    .map(|i| i.text.as_str())
                    .collect::<String>(),
                request.system_prompt
            );
        }
    }
}

#[test]
fn legacy_items_deserialize_without_inventing_attribution() {
    let item: ContextItem =
        serde_json::from_str(r#"{"label":"Core instructions","tokens":2,"text":"private"}"#)
            .unwrap();
    assert_eq!(item.prompt_kind, None);
}

#[test]
fn tool_costs_mark_only_mcp_section_schemas_as_mcp() {
    let costs = ContextCostBreakdown::from_sections(&[
        section(SectionKind::Tools, &[("builtin", 4)]),
        section(SectionKind::McpTools, &[("server", 9)]),
    ]);
    assert_eq!(
        costs.largest_tools,
        vec![
            ToolCost {
                mcp: true,
                tokens: 9
            },
            ToolCost {
                mcp: false,
                tokens: 4
            },
        ]
    );
}
