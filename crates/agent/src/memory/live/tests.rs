use super::*;
use otto_core::model::Block;

#[test]
fn reports_only_accept_known_ids_and_preserve_other_calls() {
    let mut message = Message {
        blocks: vec![
            report(
                r#"{"records":[{"id":"a","used":true},{"id":"b","used":false},{"id":"unknown","used":true}]}"#,
            ),
            report(r#"{"records":[{"id":"a","used":false}]}"#),
            report(r#"{"records":[{"id":"c","used":"no"}]}"#),
            Block {
                block_type: BlockType::ToolCall,
                tool_name: "other".into(),
                ..Block::default()
            },
        ],
        finish_reason: Some(FinishReason::ToolCalls),
        ..Message::default()
    };
    let mut reports = BTreeMap::new();
    take_reports(
        &mut message,
        &["a".into(), "b".into(), "c".into()],
        &mut reports,
    );
    assert_eq!(
        reports,
        BTreeMap::from([("a".into(), true), ("b".into(), false)])
    );
    assert_eq!(message.blocks.len(), 1);
    assert_eq!(message.blocks[0].tool_name, "other");
    assert_eq!(message.finish_reason, Some(FinishReason::ToolCalls));
}

#[test]
fn unverifiable_records_cannot_get_a_report() {
    let mut message = Message {
        blocks: vec![
            Block::text("answer"),
            report(r#"{"records":[{"id":"a","used":true}]}"#),
        ],
        finish_reason: Some(FinishReason::ToolCalls),
        ..Message::default()
    };
    let mut reports = BTreeMap::new();
    take_reports(&mut message, &[], &mut reports);
    assert!(reports.is_empty());
    assert_eq!(message.text(), "answer");
    assert_eq!(message.finish_reason, Some(FinishReason::Stop));
}

fn report(json: &str) -> Block {
    Block {
        block_type: BlockType::ToolCall,
        tool_name: REPORT_TOOL.into(),
        arguments: Some(serde_json::value::RawValue::from_string(json.into()).unwrap()),
        ..Block::default()
    }
}

#[test]
fn debug_output_shows_the_outcome_and_finished_flag_only() {
    let view = LiveRecall {
        message_id: "private-message".into(),
        outcome: RecallOutcome::Returned(2),
        records: vec![MemoryUse {
            id: "private-record".into(),
            used: Some(true),
        }],
        finished: true,
    };
    assert_eq!(
        format!("{view:?}"),
        "LiveRecall { outcome: Returned(2), finished: true, .. }"
    );
}
