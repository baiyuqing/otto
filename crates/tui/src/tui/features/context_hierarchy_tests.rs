use otto_agent::context_exclusion::{ExcludedItem, ExclusionReason, NotInRequest};
use otto_agent::context_report::{
    ContextItem, ContextReport, ContextSection, PromptPartKind, SectionKind, SentRequest,
};

use super::context::Context;
use super::{Presenter, Transition};
use crate::tui::backend::Reply;
use crate::tui::interaction::Activation;

fn item(
    label: &str,
    tokens: i64,
    kind: Option<PromptPartKind>,
    position: Option<u32>,
) -> ContextItem {
    ContextItem {
        label: label.into(),
        tokens,
        text: format!("original {label}"),
        prompt_kind: kind,
        position,
    }
}

fn report() -> ContextReport {
    let sections = vec![
        ContextSection {
            kind: SectionKind::SystemPrompt,
            tokens: 30,
            items: vec![
                item(
                    "misleading skills label",
                    10,
                    Some(PromptPartKind::CoreInstructions),
                    Some(0),
                ),
                item(
                    "workspace",
                    20,
                    Some(PromptPartKind::WorkspaceInstructions),
                    Some(1),
                ),
            ],
        },
        ContextSection {
            kind: SectionKind::Tools,
            tokens: 4,
            items: vec![item("echo", 4, None, Some(2))],
        },
        ContextSection {
            kind: SectionKind::McpTools,
            tokens: 6,
            items: vec![item("mcp", 6, None, Some(3))],
        },
        ContextSection {
            kind: SectionKind::Memory,
            tokens: 9,
            items: vec![item("prior recall", 9, None, None)],
        },
    ];
    ContextReport {
        model: "test-model".into(),
        context_window: 1000,
        compaction_threshold: 800,
        estimated_total: 999,
        estimate_complete: true,
        reported_input_tokens: Some(777),
        last_sent: Some(SentRequest {
            sent_at: 0,
            sections: sections[..3].to_vec(),
        }),
        sections,
        not_in_request: Some(NotInRequest {
            items: vec![ExcludedItem {
                label: "older message".into(),
                tokens: 8,
                text: None,
                reason: ExclusionReason::Projected,
            }],
            carried_user_messages: 0,
        }),
    }
}

fn open(report: ContextReport) -> Context {
    let mut context = Context::new();
    context.receive(Reply::Context(report));
    context
}

fn action(context: &mut Context, id: &str) {
    context.activate(Activation::Action {
        id: id.into(),
        row: None,
        fields: Default::default(),
    });
}

fn expand(context: &mut Context, label: &str) {
    let id = context
        .view()
        .rows
        .iter()
        .find(|row| row.cells[0].contains(label))
        .unwrap()
        .id
        .clone();
    assert!(matches!(
        context.activate(Activation::Open(id)),
        Transition::Stay
    ));
}

fn detail(context: &mut Context, label: &str) -> String {
    let id = context
        .view()
        .rows
        .iter()
        .find(|row| row.cells.iter().any(|cell| cell.contains(label)))
        .unwrap()
        .id
        .clone();
    let Transition::Push(document) = context.activate(Activation::Open(id)) else {
        panic!("leaf must open")
    };
    document.view().document
}

#[test]
fn hierarchy_is_additive_typed_and_every_visible_row_is_actionable() {
    let mut context = open(report());
    let view = context.view();
    assert!(view.title.contains("~40 tokens"));
    assert!(!view.title.contains("999"));
    assert!(view.notice.unwrap().contains("Last sent"));
    assert_eq!(view.rows[0].cells[1], "30");
    assert_eq!(view.rows[1].cells[1], "10");
    assert_eq!(view.rows[0].cells[2], "75%");
    assert_eq!(view.rows[1].cells[2], "25%");
    assert!(view.rows.iter().all(|row| !row.id.starts_with("cost:")));
    expand(&mut context, "System prompt");
    assert!(
        context
            .view()
            .rows
            .iter()
            .any(|r| r.cells[0].contains("Core instructions") && r.cells[1] == "10")
    );
    expand(&mut context, "Core instructions");
    let before = context.view();
    let text = detail(&mut context, "misleading skills label");
    assert!(text.contains("What:") && text.contains("Why:") && text.contains("Tokens:"));
    assert!(text.ends_with("original misleading skills label"));
    assert_eq!(before.rows, context.view().rows);
    expand(&mut context, "Core instructions");
    assert!(
        context
            .view()
            .rows
            .iter()
            .any(|r| r.cells[0].contains("Workspace instructions"))
    );
    assert!(
        !context
            .view()
            .rows
            .iter()
            .any(|r| r.cells[0].contains("misleading skills label"))
    );
    expand(&mut context, "Tool definitions");
    assert!(
        context
            .view()
            .rows
            .iter()
            .any(|r| r.cells[0].contains("Built-in tools"))
    );
    assert!(
        context
            .view()
            .rows
            .iter()
            .any(|r| r.cells[0].contains("MCP tools"))
    );
    expand(&mut context, "Built-in tools");
    assert!(detail(&mut context, "echo").contains("input schema"));
    expand(&mut context, "MCP tools");
    assert!(detail(&mut context, "mcp").ends_with("original mcp"));
    expand(&mut context, "Excluded history");
    let excluded = detail(&mut context, "older message");
    assert!(
        excluded.contains("outside request total")
            && excluded.contains("left out of the report for size")
    );
}

#[test]
fn projected_memory_reference_never_contributes_to_request_total() {
    let mut context = open(report());
    action(&mut context, "basis");
    let view = context.view();
    assert!(view.title.contains("~40 tokens"));
    assert!(view.notice.unwrap().contains("Projected next"));
    assert_eq!(
        view.rows
            .iter()
            .find(|row| row.cells[0].contains("Previous-turn memory reference"))
            .unwrap()
            .cells[2],
        "—"
    );
    expand(&mut context, "Previous-turn memory reference");
    assert!(detail(&mut context, "prior recall").contains("not in this request or its total"));
    action(&mut context, "basis");
    assert!(
        !context
            .view()
            .rows
            .iter()
            .any(|r| r.cells[0].contains("prior recall"))
    );
}

#[test]
fn opaque_absent_and_empty_content_are_explained_without_invention() {
    let mut report = report();
    report.last_sent = None;
    report.estimate_complete = false;
    report.sections = vec![ContextSection {
        kind: SectionKind::SystemPrompt,
        tokens: 12,
        items: vec![],
    }];
    let mut context = open(report.clone());
    assert!(
        context
            .view()
            .title
            .contains("partial; opaque prefix unavailable")
    );
    expand(&mut context, "System prompt");
    expand(&mut context, "Other / unattributed");
    assert!(detail(&mut context, "Content unavailable").contains("no content has been inferred"));
    report.sections[0]
        .items
        .push(item("empty", 12, None, Some(0)));
    report.sections[0].items[0].text.clear();
    let mut context = open(report);
    expand(&mut context, "System prompt");
    expand(&mut context, "Other / unattributed");
    assert!(detail(&mut context, "empty").contains("no body or schema"));
}

#[test]
fn search_request_order_and_back_navigation_keep_details_and_basis() {
    let mut context = open(report());
    expand(&mut context, "System prompt");
    let original = context.view().rows;
    action(&mut context, "search");
    context.activate(Activation::Action {
        id: "otto:search".into(),
        row: None,
        fields: [("query".into(), "original".into())].into(),
    });
    assert_eq!(context.view().rows.len(), 4);
    assert!(detail(&mut context, "echo").contains("Why:"));
    context.activate(Activation::Action {
        id: "otto:search".into(),
        row: None,
        fields: [("query".into(), String::new())].into(),
    });
    context.activate(Activation::Action {
        id: "otto:search".into(),
        row: None,
        fields: [("query".into(), String::new())].into(),
    });
    assert_eq!(context.view().rows, original);
    action(&mut context, "order");
    assert_eq!(
        context
            .view()
            .rows
            .iter()
            .map(|r| r.cells[0].as_str())
            .collect::<Vec<_>>(),
        ["1", "2", "3", "4"]
    );
    assert!(detail(&mut context, "mcp").contains("Original body / schema"));
}

#[test]
fn inspector_retains_cost_rows_and_raw_helper_semantics() {
    let mut context = Context::for_inspector();
    context.receive(Reply::Context(report()));
    assert!(
        context
            .view()
            .rows
            .iter()
            .any(|r| r.id.starts_with("cost:"))
    );
    assert_eq!(
        context.token_segments().iter().map(|(_, n)| n).sum::<i64>(),
        40
    );
    let id = serde_json::to_string(&("item", 0usize, Some(0usize))).unwrap();
    assert_eq!(
        context.preview(&id).unwrap().text,
        "original misleading skills label"
    );
}
