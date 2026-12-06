use super::*;
use crate::agent::context_report::{ContextItem, sections};
use crate::provider::Request;

fn section(kind: SectionKind, values: &[(&str, i64)]) -> ContextSection {
    ContextSection {
        kind,
        tokens: values.iter().map(|(_, n)| n).sum(),
        items: values
            .iter()
            .map(|(label, tokens)| ContextItem {
                label: (*label).into(),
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
            ("Core instructions".into(), "a".into()),
            ("Capability context".into(), "b".into()),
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
        &[("Workspace instructions".into(), "private".into())],
        "",
    );
    let costs = ContextCostBreakdown::from_sections(&mismatched);
    assert_eq!(costs.workspace_tokens, 0);
    assert_eq!(costs.other_prompt_tokens, unsplit[0].tokens);
}
