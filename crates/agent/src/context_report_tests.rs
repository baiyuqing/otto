use super::*;
use otto_core::model::Block;

fn kinds(sections: &[ContextSection]) -> Vec<(SectionKind, Vec<String>)> {
    sections
        .iter()
        .map(|section| {
            (
                section.kind,
                section
                    .items
                    .iter()
                    .map(|item| item.label.clone())
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn matched_prompt_parts_carry_their_typed_attribution() {
    let request = Request {
        system_prompt: "core\nworkspace\nsuffix".into(),
        ..Request::default()
    };
    let parts = [
        (PromptPartKind::CoreInstructions, "core\n".to_owned()),
        (
            PromptPartKind::WorkspaceInstructions,
            "workspace\n".to_owned(),
        ),
    ];
    let sections = sections(&request, &parts, "");
    let attribution: Vec<_> = sections[0]
        .items
        .iter()
        .map(|item| (item.label.as_str(), item.prompt_kind, item.text.as_str()))
        .collect();
    assert_eq!(
        attribution,
        vec![
            (
                "Core instructions",
                Some(PromptPartKind::CoreInstructions),
                "core\n"
            ),
            (
                "Workspace instructions",
                Some(PromptPartKind::WorkspaceInstructions),
                "workspace\n"
            ),
            ("Request context", None, "suffix"),
        ]
    );
}

#[test]
fn report_without_estimate_complete_field_decodes_as_complete() {
    let report: ContextReport = serde_json::from_str(
        r#"{"model":"m","context_window":100,"compaction_threshold":80,
            "estimated_total":5,"reported_input_tokens":null,"sections":[]}"#,
    )
    .unwrap();
    assert!(report.estimate_complete);
    let explicit: ContextReport = serde_json::from_str(
        r#"{"model":"m","context_window":100,"compaction_threshold":80,
            "estimated_total":5,"estimate_complete":false,"reported_input_tokens":null,"sections":[]}"#,
    )
    .unwrap();
    assert!(!explicit.estimate_complete);
}

#[test]
fn only_context_messages_of_the_compaction_type_are_summaries() {
    let request = Request {
        system_prompt: "s".into(),
        messages: vec![
            Message {
                role: Role::Context,
                context_type: COMPACTION_CONTEXT_TYPE.into(),
                blocks: vec![Block::text("summary")],
                ..Message::default()
            },
            Message {
                role: Role::Context,
                context_type: "other_context".into(),
                blocks: vec![Block::text("other context")],
                ..Message::default()
            },
            Message {
                role: Role::User,
                context_type: COMPACTION_CONTEXT_TYPE.into(),
                blocks: vec![Block::text("user text")],
                ..Message::default()
            },
        ],
        ..Request::default()
    };
    assert_eq!(
        kinds(&sections(&request, &[], "")),
        vec![
            (SectionKind::SystemPrompt, vec!["System prompt".to_owned()]),
            (
                SectionKind::CompactionSummary,
                vec!["#1 context".to_owned()]
            ),
            (
                SectionKind::Messages,
                vec!["#2 context".to_owned(), "#3 user".to_owned()]
            ),
        ]
    );
}

#[test]
fn label_names_the_first_tool_block_with_a_non_empty_tool_name() {
    let unnamed_call = Block {
        block_type: BlockType::ToolCall,
        tool_call_id: "c1".into(),
        ..Block::default()
    };
    let named_result = Block {
        block_type: BlockType::ToolResult,
        tool_call_id: "c1".into(),
        tool_name: "read".into(),
        text: "ok".into(),
        ..Block::default()
    };
    let message = Message {
        role: Role::Tool,
        blocks: vec![unnamed_call.clone(), named_result],
        ..Message::default()
    };
    assert_eq!(message_label(1, &message), "#2 tool read");
    let only_unnamed = Message {
        role: Role::Assistant,
        blocks: vec![Block::text("t"), unnamed_call],
        ..Message::default()
    };
    assert_eq!(message_label(0, &only_unnamed), "#1 assistant");
}

#[test]
fn message_text_renders_images_as_a_mime_type_marker() {
    let message = Message {
        role: Role::User,
        blocks: vec![Block::text("look"), Block::image("AAAA", "image/png")],
        ..Message::default()
    };
    assert_eq!(message_text(&message), "look\n[image image/png]");
}
