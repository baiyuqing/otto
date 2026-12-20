use super::*;
use otto_core::model::{Block, Message, ToolDefinition};

fn result(id: &str, name: &str, text: &str) -> Message {
    Message {
        id: id.into(),
        role: Role::Tool,
        blocks: vec![Block {
            block_type: BlockType::ToolResult,
            tool_name: name.into(),
            text: text.into(),
            ..Block::default()
        }],
        ..Message::default()
    }
}

fn definition(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        ..ToolDefinition::default()
    }
}

#[test]
fn counts_utf8_and_only_repeats_identifiable_results_on_adjacent_handoffs() {
    let mut tracker = ToolResultTracker::default();
    let mut request = Request {
        tools: vec![definition("read")],
        messages: vec![result("first", "read", "é"), result("", "read", "abc")],
        ..Request::default()
    };
    let first = tracker.record(&request);
    assert_eq!(first[0].tool.as_deref(), Some("read"));
    assert_eq!(first[0].blocks, 2);
    assert_eq!(first[0].text_bytes, 5);
    assert_eq!(first[0].repeated_blocks, 0);

    request.messages[0].blocks[0].text = "summary".into();
    request.messages.push(result("second", "read", "summary"));
    let second = tracker.record(&request);
    assert_eq!(second[0].blocks, 3);
    assert_eq!(second[0].text_bytes, 17);
    assert_eq!(second[0].repeated_blocks, 1);
    assert_eq!(second[0].repeated_text_bytes, 7);
    assert!(tracker.record(&Request::default()).is_empty());
    assert_eq!(tracker.record(&request)[0].repeated_blocks, 0);
}

#[test]
fn preserves_totals_without_logging_unregistered_or_excess_names() {
    let mut tracker = ToolResultTracker::default();
    let mut request = Request::default();
    for i in 0..(MAX_NAMED_TOOLS + 1) {
        let name = format!("tool_{i}");
        request.tools.push(definition(&name));
        request.messages.push(result(&name, &name, "data"));
    }
    request
        .messages
        .push(result("other", "unregistered", "data"));
    let groups = tracker.record(&request);
    assert_eq!(groups.len(), MAX_NAMED_TOOLS + 1);
    let other = groups.iter().find(|group| group.tool.is_none()).unwrap();
    assert_eq!(other.blocks, 2);
    assert_eq!(other.text_bytes, 8);
    let wire = serde_json::to_string(&groups).unwrap();
    assert!(!wire.contains("unregistered") && !wire.contains("data"));
}

#[test]
fn names_only_registered_tools_with_a_bounded_ascii_name() {
    let mut tracker = ToolResultTracker::default();
    let request = Request {
        tools: vec![definition("read"), definition("bad name")],
        messages: vec![
            result("a", "read", "1"),
            result("b", "unregistered_tool", "22"),
            result("c", "bad name", "333"),
        ],
        ..Request::default()
    };
    let groups = tracker.record(&request);
    let summary: Vec<_> = groups
        .iter()
        .map(|group| (group.tool.as_deref(), group.blocks, group.text_bytes))
        .collect();
    assert_eq!(summary, vec![(None, 2, 5), (Some("read"), 1, 1)]);
}

#[test]
fn a_repeated_name_or_the_unnamed_group_does_not_use_a_named_slot() {
    let mut tracker = ToolResultTracker::default();
    let mut request = Request::default();
    request
        .messages
        .push(result("unnamed", "unregistered", "x"));
    for i in 0..MAX_NAMED_TOOLS {
        let name = format!("tool_{i:02}");
        request.tools.push(definition(&name));
        request
            .messages
            .push(result(&format!("{name}-1"), &name, "x"));
        request
            .messages
            .push(result(&format!("{name}-2"), &name, "x"));
    }
    let groups = tracker.record(&request);
    assert_eq!(groups.len(), MAX_NAMED_TOOLS + 1);
    assert_eq!(groups[0].tool, None);
    assert_eq!(groups[0].blocks, 1);
    for (i, group) in groups[1..].iter().enumerate() {
        assert_eq!(group.tool, Some(format!("tool_{i:02}")));
        assert_eq!(group.blocks, 2);
    }
}
