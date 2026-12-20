use super::*;
use otto_core::model::{
    Block, EffectCertainty, OperationDisposition, OperationId, OperationOutcome,
};
use otto_core::tool::ToolResult;
use otto_redact::redactor::Redactor;

#[test]
fn observer_streams_cumulative_safe_text_before_usage_or_completion() {
    let tasks = Tasks::new();
    let task = tasks.add(Task::default(), None, None).expect("task");
    tasks.mark_running(&task.id, Utc::now());
    let redactor = Redactor::new(&["fixture-secret".into()]);
    let mut stream = redactor.new_stream();
    for delta in [
        "visible ",
        "fixture-",
        "secret",
        " after text sufficiently long to flush the visible prefix",
    ] {
        tasks.observe(
            &task.id,
            &Event::TextDelta {
                text: stream.write(delta),
            },
        );
    }
    tasks.observe(
        &task.id,
        &Event::ReasoningDelta {
            text: "private reasoning".into(),
        },
    );
    let (snapshot, _) = tasks.observer_tasks();
    assert_eq!(snapshot[0].row.status, "running");
    let text: String = snapshot[0]
        .entries
        .iter()
        .map(|entry| entry.text.as_str())
        .collect();
    assert!(text.contains("visible"));
    assert!(!text.contains("fixture-secret"));
    assert!(!text.contains("private reasoning"));
    tasks.observe(
        &task.id,
        &Event::TextDelta {
            text: " more".into(),
        },
    );
    let (next, _) = tasks.observer_tasks();
    assert!(next[0].entries[0].text.ends_with(" more"));
    assert!(next[0].entries[0].text.starts_with(&text));
}

#[test]
fn observer_tool_results_follow_operation_attempt_and_call_not_name() {
    let mut projection = Projection::default();
    for (operation, args) in [("op1", "one"), ("op2", "two")] {
        projection.event(&Event::ToolCallStarted {
            operation_id: OperationId::new(operation).expect("operation"),
            attempt: 1,
            tool_name: "read".into(),
            tool_call_id: "reused".into(),
            arguments: args.into(),
        });
    }
    projection.event(&Event::ToolCallFinished {
        operation_id: OperationId::new("op1").expect("operation"),
        attempt: 1,
        tool_name: "read".into(),
        tool_call_id: "reused".into(),
        result: ToolResult::error("one failed"),
        outcome: OperationOutcome {
            disposition: OperationDisposition::Error,
            effect_certainty: EffectCertainty::KnownNoEffect,
            stop_reason: None,
        },
    });
    let entries = projection.snapshot();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].tool_args, "one");
    assert_eq!(entries[0].tool_output, "one failed");
    assert!(entries[0].tool_done && entries[0].tool_error);
    assert_eq!(entries[1].tool_args, "two");
    assert!(!entries[1].tool_done);
}

#[test]
fn observer_bounds_entries_bytes_and_registry_capture() {
    let mut projection = Projection::default();
    for index in 0..200 {
        projection.tool(index.to_string(), "read", &"界".repeat(5000));
        projection.tool_result(index.to_string(), "read", &"output".repeat(2000), false);
    }
    assert!(projection.entries.len() <= MAX_ENTRIES);
    assert!(projection.bytes() <= MAX_TAIL_BYTES);
    assert!(projection.snapshot()[0].text.contains("truncated"));
    let tasks = Tasks::new();
    for _ in 0..MAX_TASKS + 4 {
        tasks.add(Task::default(), None, None).expect("task");
    }
    let (snapshot, truncated) = tasks.observer_tasks();
    assert!(truncated);
    assert_eq!(snapshot.len(), MAX_TASKS);
    assert_eq!(
        tasks
            .lock()
            .entries
            .values()
            .filter(|entry| entry.observer.is_some())
            .count(),
        MAX_TASKS
    );
    assert!(snapshot.iter().all(|task| !task.missing));
}

#[test]
fn observer_transcript_omits_prompts_and_reasoning() {
    let messages = vec![
        Message {
            role: Role::User,
            blocks: vec![Block::text("private prompt")],
            ..Default::default()
        },
        Message {
            role: Role::Assistant,
            blocks: vec![Block::text("visible answer")],
            ..Default::default()
        },
    ];
    let projection = Projection::transcript(&messages);
    let entries = projection.snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].text, "visible answer");
}

const NOTICE: &str = "Earlier observer output truncated; showing bounded recent output.";

fn entries_json(projection: &Projection) -> serde_json::Value {
    serde_json::to_value(projection.snapshot()).expect("entries serialize")
}

fn system_json(text: &str) -> serde_json::Value {
    serde_json::json!({"kind": "system", "text": text, "tool_name": "", "tool_args": "",
        "tool_output": "", "tool_done": false, "tool_error": false})
}

fn assistant_json(text: &str) -> serde_json::Value {
    serde_json::json!({"kind": "assistant", "text": text, "tool_name": "", "tool_args": "",
        "tool_output": "", "tool_done": false, "tool_error": false})
}

fn tool_json(name: &str, args: &str, output: &str, done: bool, error: bool) -> serde_json::Value {
    serde_json::json!({"kind": "tool", "text": "", "tool_name": name, "tool_args": args,
        "tool_output": output, "tool_done": done, "tool_error": error})
}

fn finished(operation: &str, call: &str, result: ToolResult) -> Event {
    Event::ToolCallFinished {
        operation_id: OperationId::new(operation).expect("operation"),
        attempt: 1,
        tool_name: "read".into(),
        tool_call_id: call.into(),
        result,
        outcome: OperationOutcome {
            disposition: OperationDisposition::Succeeded,
            effect_certainty: EffectCertainty::KnownNoEffect,
            stop_reason: None,
        },
    }
}

fn started(operation: &str, call: &str, arguments: &str) -> Event {
    Event::ToolCallStarted {
        operation_id: OperationId::new(operation).expect("operation"),
        attempt: 1,
        tool_name: "read".into(),
        tool_call_id: call.into(),
        arguments: arguments.into(),
    }
}

#[test]
fn observer_keeps_exactly_max_entries_and_evicts_the_oldest_beyond_it() {
    let mut projection = Projection::default();
    for index in 0..MAX_ENTRIES {
        projection.system(&format!("e{index}"));
    }
    let expected: Vec<_> = (0..MAX_ENTRIES)
        .map(|index| system_json(&format!("e{index}")))
        .collect();
    assert_eq!(
        entries_json(&projection),
        serde_json::Value::Array(expected)
    );

    projection.system("last");
    let mut expected = vec![system_json(NOTICE)];
    expected.extend((1..MAX_ENTRIES).map(|index| system_json(&format!("e{index}"))));
    expected.push(system_json("last"));
    assert_eq!(
        entries_json(&projection),
        serde_json::Value::Array(expected)
    );
}

#[test]
fn observer_keeps_exactly_the_tail_byte_budget_and_evicts_beyond_it() {
    // 16 entries of 4096 bytes and empty identities are exactly 64 KiB.
    let mut projection = Projection::default();
    for index in 0..16u8 {
        projection.system(&char::from(b'a' + index).to_string().repeat(MAX_FIELD_BYTES));
    }
    assert_eq!(MAX_TAIL_BYTES, 65_536);
    assert_eq!(projection.bytes(), 65_536);
    let snapshot = projection.snapshot();
    assert_eq!(snapshot.len(), 16, "the budget is inclusive");
    assert_eq!(snapshot[0].text, "a".repeat(MAX_FIELD_BYTES));

    projection.system(&"q".repeat(MAX_FIELD_BYTES));
    let snapshot = projection.snapshot();
    assert_eq!(snapshot.len(), 17);
    assert_eq!(snapshot[0].text, NOTICE);
    assert_eq!(snapshot[1].text, "b".repeat(MAX_FIELD_BYTES));
    assert_eq!(snapshot[16].text, "q".repeat(MAX_FIELD_BYTES));
    assert_eq!(projection.bytes(), 65_536);
}

#[test]
fn observer_bytes_sum_identity_text_and_every_tool_field() {
    let mut projection = Projection::default();
    projection.tool("abc".into(), "read", "xy");
    projection.tool_result("abc".into(), "read", "12345", false);
    // identity 3 + text 0 + name 4 + args 2 + output 5.
    assert_eq!(projection.bytes(), 14);
    projection.system("hello");
    assert_eq!(projection.bytes(), 19);
}

#[test]
fn observer_trims_an_appended_assistant_field_to_its_last_4096_bytes() {
    let mut exact = Projection::default();
    exact.text(&"a".repeat(4000));
    exact.text(&"b".repeat(96));
    assert_eq!(
        entries_json(&exact),
        serde_json::json!([assistant_json(&("a".repeat(4000) + &"b".repeat(96)))]),
        "a field of exactly 4096 bytes is not truncated"
    );

    let mut over = Projection::default();
    over.text(&"a".repeat(4000));
    over.text(&"b".repeat(200));
    assert_eq!(
        entries_json(&over),
        serde_json::json!([
            system_json(NOTICE),
            assistant_json(&("a".repeat(3896) + &"b".repeat(200)))
        ])
    );
}

#[test]
fn observer_flags_only_a_first_assistant_delta_longer_than_the_field_limit() {
    let mut exact = Projection::default();
    exact.text(&"x".repeat(MAX_FIELD_BYTES));
    assert_eq!(
        entries_json(&exact),
        serde_json::json!([assistant_json(&"x".repeat(MAX_FIELD_BYTES))])
    );

    let mut over = Projection::default();
    over.text(&format!(
        "{}{}",
        "y".repeat(904),
        "x".repeat(MAX_FIELD_BYTES)
    ));
    assert_eq!(
        entries_json(&over),
        serde_json::json!([
            system_json(NOTICE),
            assistant_json(&"x".repeat(MAX_FIELD_BYTES))
        ])
    );
}

#[test]
fn observer_keeps_an_earlier_truncation_flag_when_a_short_delta_is_appended() {
    let mut projection = Projection::default();
    projection.tool("1".into(), "read", &"x".repeat(5000));
    projection.text("a");
    projection.text("b");
    assert_eq!(
        entries_json(&projection),
        serde_json::json!([
            system_json(NOTICE),
            tool_json("read", &"x".repeat(MAX_FIELD_BYTES), "", false, false),
            assistant_json("ab")
        ])
    );
}

#[test]
fn observer_flags_a_tool_name_or_arguments_longer_than_the_field_limit() {
    let mut long_name = Projection::default();
    long_name.tool("1".into(), &"n".repeat(5000), "");
    assert_eq!(
        entries_json(&long_name),
        serde_json::json!([
            system_json(NOTICE),
            tool_json(&"n".repeat(MAX_FIELD_BYTES), "", "", false, false)
        ])
    );

    let mut long_args = Projection::default();
    long_args.tool("1".into(), "read", &"a".repeat(5000));
    assert_eq!(
        entries_json(&long_args),
        serde_json::json!([
            system_json(NOTICE),
            tool_json("read", &"a".repeat(MAX_FIELD_BYTES), "", false, false)
        ])
    );

    let mut exact = Projection::default();
    exact.tool(
        "1".into(),
        &"n".repeat(MAX_FIELD_BYTES),
        &"a".repeat(MAX_FIELD_BYTES),
    );
    assert_eq!(
        entries_json(&exact),
        serde_json::json!([tool_json(
            &"n".repeat(MAX_FIELD_BYTES),
            &"a".repeat(MAX_FIELD_BYTES),
            "",
            false,
            false
        )])
    );
}

#[test]
fn observer_result_completes_its_started_call_and_keeps_its_arguments() {
    let mut projection = Projection::default();
    projection.event(&started("op1", "call", "{\"path\":\"a\"}"));
    projection.event(&finished(
        "op1",
        "call",
        ToolResult {
            content: "body".into(),
            ..ToolResult::default()
        },
    ));
    assert_eq!(
        entries_json(&projection),
        serde_json::json!([tool_json("read", "{\"path\":\"a\"}", "body", true, false)])
    );
}

#[test]
fn observer_result_without_a_started_call_creates_its_tool_entry() {
    let mut projection = Projection::default();
    projection.system("note");
    projection.tool_result("orphan".into(), "read", "out", false);
    assert_eq!(
        entries_json(&projection),
        serde_json::json!([
            system_json("note"),
            tool_json("read", "", "out", true, false)
        ])
    );
}

#[test]
fn observer_flags_only_tool_output_longer_than_the_field_limit() {
    let mut exact = Projection::default();
    exact.tool_result("1".into(), "read", &"o".repeat(MAX_FIELD_BYTES), false);
    assert_eq!(
        entries_json(&exact),
        serde_json::json!([tool_json(
            "read",
            "",
            &"o".repeat(MAX_FIELD_BYTES),
            true,
            false
        )])
    );

    let mut over = Projection::default();
    over.tool_result("1".into(), "read", &"o".repeat(5000), true);
    assert_eq!(
        entries_json(&over),
        serde_json::json!([
            system_json(NOTICE),
            tool_json("read", "", &"o".repeat(MAX_FIELD_BYTES), true, true)
        ])
    );
}

#[test]
fn observer_interrupted_retry_adds_a_system_entry_and_closes_the_assistant_entry() {
    let retry = |interrupted_output| Event::ProviderRetry {
        operation_id: OperationId::new("op").expect("operation"),
        attempt: 1,
        max_attempts: 3,
        delay: std::time::Duration::from_secs(1),
        reason: "overloaded".into(),
        interrupted_output,
    };
    let mut projection = Projection::default();
    projection.event(&Event::TextDelta { text: "a".into() });
    projection.event(&retry(false));
    projection.event(&Event::TextDelta { text: "b".into() });
    projection.event(&retry(true));
    projection.event(&Event::TextDelta { text: "c".into() });
    assert_eq!(
        entries_json(&projection),
        serde_json::json!([
            assistant_json("ab"),
            system_json("Provider retry: preceding partial output was interrupted."),
            assistant_json("c")
        ])
    );
}

#[test]
fn observer_provider_usage_closes_the_assistant_entry() {
    let mut projection = Projection::default();
    projection.event(&Event::TextDelta { text: "a".into() });
    projection.event(&Event::ProviderUsage {
        usage: otto_core::model::Usage::default(),
        present: false,
        cached_input_tokens_present: false,
    });
    projection.event(&Event::TextDelta { text: "b".into() });
    assert_eq!(
        entries_json(&projection),
        serde_json::json!([assistant_json("a"), assistant_json("b")])
    );
}

#[test]
fn observer_transcript_projects_tool_calls_and_tool_results() {
    let call = Block {
        block_type: BlockType::ToolCall,
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        invocation_id: "op1".into(),
        invocation_attempt: Some(1),
        arguments: Some(crate::doubles::raw("{\"path\":\"a\"}")),
        ..Block::default()
    };
    let result = Block {
        block_type: BlockType::ToolResult,
        tool_call_id: "call-1".into(),
        tool_name: "read".into(),
        invocation_id: "op1".into(),
        invocation_attempt: Some(1),
        text: "file body".into(),
        is_error: true,
        ..Block::default()
    };
    let messages = vec![
        Message {
            role: Role::Assistant,
            blocks: vec![Block::text("calling"), call],
            ..Default::default()
        },
        Message {
            role: Role::Tool,
            blocks: vec![result],
            ..Default::default()
        },
    ];
    let projection = Projection::transcript(&messages);
    assert_eq!(
        entries_json(&projection),
        serde_json::json!([
            assistant_json("calling"),
            tool_json("read", "{\"path\":\"a\"}", "file body", true, true)
        ])
    );
}

#[test]
fn observer_task_list_is_not_truncated_at_exactly_max_tasks() {
    let tasks = Tasks::new();
    for _ in 0..MAX_TASKS {
        tasks.add(Task::default(), None, None).expect("task");
    }
    let (snapshot, truncated) = tasks.observer_tasks();
    assert!(!truncated);
    assert_eq!(snapshot.len(), MAX_TASKS);
    assert_eq!(snapshot[0].row.task_id, format!("t{MAX_TASKS}"));
}

struct DiscardingRecorder;

impl crate::record::Recorder for DiscardingRecorder {
    fn upsert(&self, _context: &crate::record::TaskContext, _task: &Task) {}
}

#[test]
fn observer_row_copies_safe_task_fields_and_omits_inputs_and_results() {
    let at = |seconds| chrono::DateTime::from_timestamp(seconds, 0).expect("timestamp");
    let tasks = Tasks::with_recorder(
        Arc::new(DiscardingRecorder),
        crate::record::TaskContext {
            parent_session: "parent-1".into(),
            parent_session_path: "<workspace>/parent-1.jsonl".into(),
            workspace: "<workspace>".into(),
            pid: 7,
            process_started_at: "2026-01-01T00:00:00Z".into(),
        },
    );
    let task = tasks
        .add(
            Task {
                name: "lint".into(),
                agent: "reviewer".into(),
                description: "check lint".into(),
                prompt: "private prompt".into(),
                context: "fresh".into(),
                model: "test-model".into(),
                model_source: ModelSource::Explicit,
                created_at: Some(at(1)),
                ..Task::default()
            },
            None,
            None,
        )
        .expect("task");
    tasks.mark_running(&task.id, at(2));
    tasks.record_provider_step(
        &task.id,
        otto_core::model::Usage {
            input_tokens: 10,
            output_tokens: 4,
            cached_input_tokens: 3,
            ..Default::default()
        },
        "step text",
        true,
        true,
    );
    tasks.record_tool_call(&task.id, "read");
    tasks.finish(
        &task.id,
        TaskStatus::Failed,
        at(3),
        "private result",
        "boom",
    );
    let (snapshot, truncated) = tasks.observer_tasks();
    assert!(!truncated);
    assert_eq!(snapshot.len(), 1);
    assert!(!snapshot[0].missing);
    assert_eq!(
        snapshot[0].row,
        TaskRow {
            parent_session: "parent-1".into(),
            task_id: "t1".into(),
            name: "lint".into(),
            agent: "reviewer".into(),
            description: "check lint".into(),
            model: "test-model".into(),
            model_source: ModelSource::Explicit,
            status: "failed".into(),
            created_at: "1970-01-01T00:00:01+00:00".into(),
            started_at: "1970-01-01T00:00:02+00:00".into(),
            finished_at: "1970-01-01T00:00:03+00:00".into(),
            steps: 1,
            tool_calls: 1,
            last_tool: "read".into(),
            input_tokens: 10,
            output_tokens: 4,
            cached_tokens: 3,
            error: "boom".into(),
            ..TaskRow::default()
        }
    );
}
