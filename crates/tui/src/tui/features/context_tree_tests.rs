//! Rows, shares, expansion and collapse of the `/context` request hierarchy.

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

fn section(kind: SectionKind, tokens: i64, items: Vec<ContextItem>) -> ContextSection {
    ContextSection {
        kind,
        tokens,
        items,
    }
}

fn system_prompt() -> ContextSection {
    section(
        SectionKind::SystemPrompt,
        30,
        vec![
            item("core", 10, Some(PromptPartKind::CoreInstructions), Some(0)),
            item(
                "workspace",
                20,
                Some(PromptPartKind::WorkspaceInstructions),
                Some(1),
            ),
        ],
    )
}

/// The last sent request (60 tokens) has every group kind; the built-in tools
/// section is 3 tokens larger than its one item. The projected next request
/// (40 tokens) has a previous-turn memory reference of 10 tokens.
fn report() -> ContextReport {
    ContextReport {
        model: "test-model".into(),
        context_window: 0,
        compaction_threshold: 0,
        estimated_total: 0,
        estimate_complete: true,
        reported_input_tokens: None,
        sections: vec![
            system_prompt(),
            section(
                SectionKind::Memory,
                10,
                vec![item("Memory (last turn)", 10, None, None)],
            ),
            section(
                SectionKind::Messages,
                10,
                vec![item("#1 user", 10, None, Some(2))],
            ),
        ],
        last_sent: Some(SentRequest {
            sent_at: 0,
            sections: vec![
                system_prompt(),
                section(SectionKind::Tools, 7, vec![item("echo", 4, None, Some(2))]),
                section(
                    SectionKind::McpTools,
                    6,
                    vec![item("mcp", 6, None, Some(3))],
                ),
                section(
                    SectionKind::Memory,
                    5,
                    vec![item("Memory recall", 5, None, Some(4))],
                ),
                section(
                    SectionKind::Messages,
                    12,
                    vec![
                        item("#1 user", 8, None, Some(5)),
                        item("#2 assistant", 4, None, Some(6)),
                    ],
                ),
            ],
        }),
        not_in_request: None,
    }
}

fn open() -> Context {
    let mut context = Context::new();
    context.receive(Reply::Context(report()));
    context
}

fn rows(context: &Context) -> Vec<[String; 3]> {
    context
        .view()
        .rows
        .into_iter()
        .map(|row| <[String; 3]>::try_from(row.cells).unwrap())
        .collect()
}

fn names(context: &Context) -> Vec<String> {
    rows(context).into_iter().map(|[name, ..]| name).collect()
}

/// Enter on the row whose first cell is exactly `name`.
fn enter(context: &mut Context, name: &str) -> Transition {
    let id = context
        .view()
        .rows
        .into_iter()
        .find(|row| row.cells[0] == name)
        .unwrap_or_else(|| panic!("no row {name:?} in {:?}", names(context)))
        .id;
    context.activate(Activation::Open(id))
}

fn toggle(context: &mut Context, name: &str) {
    assert!(matches!(enter(context, name), Transition::Stay), "{name}");
}

const SYSTEM: &str = "▸ System prompt";
const TOOLS: &str = "▸ Tool definitions";
const MEMORY: &str = "▸ Memory recall";
const MESSAGES: &str = "▸ Messages (2)";

#[test]
fn the_sent_request_groups_memory_and_messages_by_section_with_shares_of_its_total() {
    let context = open();
    assert_eq!(
        rows(&context),
        [
            ["▸ System prompt", "30", "50%"],
            ["▸ Tool definitions", "13", "21%"],
            ["▸ Memory recall", "5", "8%"],
            ["▸ Messages (2)", "12", "20%"],
        ]
        .map(|row| row.map(str::to_owned))
    );
}

#[test]
fn expanded_groups_indent_their_children_and_show_unattributed_section_tokens() {
    let mut context = open();
    toggle(&mut context, SYSTEM);
    toggle(&mut context, "  ▸ Core instructions");
    assert_eq!(
        rows(&context),
        [
            ["▾ System prompt", "30", "50%"],
            ["  ▾ Core instructions", "10", "16%"],
            ["    ↗ core", "10", "16%"],
            ["  ▸ Workspace instructions", "20", "33%"],
            [TOOLS, "13", "21%"],
            [MEMORY, "5", "8%"],
            [MESSAGES, "12", "20%"],
        ]
        .map(|row| row.map(str::to_owned))
    );

    toggle(&mut context, TOOLS);
    toggle(&mut context, "  ▸ Built-in tools");
    assert_eq!(
        rows(&context),
        [
            [SYSTEM, "30", "50%"],
            ["▾ Tool definitions", "13", "21%"],
            ["  ▾ Built-in tools", "7", "11%"],
            ["    ↗ echo", "4", "6%"],
            ["    ↗ Content unavailable in report", "3", "5%"],
            ["  ▸ MCP tools", "6", "10%"],
            [MEMORY, "5", "8%"],
            [MESSAGES, "12", "20%"],
        ]
        .map(|row| row.map(str::to_owned))
    );

    toggle(&mut context, "  ▸ MCP tools");
    assert_eq!(
        names(&context)[2..6],
        ["  ▸ Built-in tools", "  ▾ MCP tools", "    ↗ mcp", MEMORY]
    );

    toggle(&mut context, MESSAGES);
    assert_eq!(
        names(&context)[3..],
        ["▾ Messages (2)", "  ↗ #1 user", "  ↗ #2 assistant"]
    );
}

#[test]
fn collapsing_a_nested_group_keeps_its_parent_open_and_collapsing_a_root_closes_it() {
    let mut context = open();
    toggle(&mut context, SYSTEM);
    let system_open = names(&context);
    assert_eq!(
        system_open,
        [
            "▾ System prompt",
            "  ▸ Core instructions",
            "  ▸ Workspace instructions",
            TOOLS,
            MEMORY,
            MESSAGES
        ]
    );
    toggle(&mut context, "  ▸ Core instructions");
    toggle(&mut context, "  ▾ Core instructions");
    assert_eq!(names(&context), system_open);
    toggle(&mut context, "  ▸ Workspace instructions");
    assert_eq!(names(&context)[3], "    ↗ workspace");
    toggle(&mut context, "  ▾ Workspace instructions");
    assert_eq!(names(&context), system_open);
    toggle(&mut context, "▾ System prompt");
    assert_eq!(names(&context), [SYSTEM, TOOLS, MEMORY, MESSAGES]);

    toggle(&mut context, TOOLS);
    let tools_open = [
        SYSTEM,
        "▾ Tool definitions",
        "  ▸ Built-in tools",
        "  ▸ MCP tools",
        MEMORY,
        MESSAGES,
    ];
    assert_eq!(names(&context), tools_open);
    toggle(&mut context, "  ▸ Built-in tools");
    toggle(&mut context, "  ▾ Built-in tools");
    assert_eq!(names(&context), tools_open);
    toggle(&mut context, "  ▸ MCP tools");
    toggle(&mut context, "  ▾ MCP tools");
    assert_eq!(names(&context), tools_open);
    toggle(&mut context, "▾ Tool definitions");
    assert_eq!(names(&context), [SYSTEM, TOOLS, MEMORY, MESSAGES]);

    // Collapsing a root while one of its descendants is open closes it too.
    toggle(&mut context, TOOLS);
    toggle(&mut context, "  ▸ MCP tools");
    toggle(&mut context, "▾ Tool definitions");
    assert_eq!(names(&context), [SYSTEM, TOOLS, MEMORY, MESSAGES]);
}

#[test]
fn sent_memory_recall_is_part_of_the_request_and_explained_as_recalled_information() {
    let mut context = open();
    toggle(&mut context, MEMORY);
    assert_eq!(
        names(&context)[2..4],
        ["▾ Memory recall", "  ↗ Memory recall"]
    );
    let Transition::Push(document) = enter(&mut context, "  ↗ Memory recall") else {
        panic!("a leaf opens its explanation");
    };
    assert_eq!(
        document.view().document,
        "What: Memory recall\nWhy: Supplies recalled information selected for this sent request.\n\
         Tokens: ~5 (section estimate, not provider usage).\n\nOriginal body / schema\n\
         original Memory recall"
    );
}

#[test]
fn the_projected_reference_is_outside_the_total_and_has_no_empty_memory_group() {
    let mut context = open();
    context.activate(Activation::Action {
        id: "basis".into(),
        row: None,
        fields: Default::default(),
    });
    assert_eq!(
        rows(&context),
        [
            ["▸ System prompt", "30", "75%"],
            ["▸ Messages (1)", "10", "25%"],
            [
                "▸ Previous-turn memory reference — outside total; next recall unknown",
                "10",
                "—"
            ],
        ]
        .map(|row| row.map(str::to_owned))
    );
}
