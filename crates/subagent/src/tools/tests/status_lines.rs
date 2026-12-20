//! The `agent_status` row and history formats, the running-task count and
//! the activity line that only a non-final task shows.

use super::*;
use chrono::{DateTime, Utc};
use otto_core::model::{Block, BlockType, Message, Role};

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).expect("a valid timestamp")
}

/// The tools column is blank for a task without tool calls and counts the
/// calls otherwise.
#[test]
fn the_status_row_tools_column_is_blank_until_a_tool_call() {
    let mut running = Task {
        id: "t1".into(),
        agent: "explorer".into(),
        status: TaskStatus::Running,
        started_at: Some(at(100)),
        last_tool: "grep".into(),
        prompt: "find it".into(),
        ..Task::default()
    };
    let now = at(142);

    assert_eq!(
        status_line(&running, now),
        format!(
            "t1   (explorer) running      42s{}grep{}find it",
            " ".repeat(12),
            " ".repeat(21)
        )
    );
    running.tool_calls = 1;
    assert_eq!(
        status_line(&running, now),
        format!(
            "t1   (explorer) running      42s    1 tool  grep{}find it",
            " ".repeat(21)
        )
    );
    running.tool_calls = 3;
    assert_eq!(
        status_line(&running, now),
        format!(
            "t1   (explorer) running      42s   3 tools  grep{}find it",
            " ".repeat(21)
        )
    );
}

fn assistant_call(tool_name: &str, arguments: Option<&str>) -> Message {
    Message {
        role: Role::Assistant,
        blocks: vec![Block {
            block_type: BlockType::ToolCall,
            tool_name: tool_name.into(),
            arguments: arguments.map(raw),
            ..Block::default()
        }],
        ..Message::default()
    }
}

/// A call without arguments has no trailing space; a call with arguments
/// shows them as compact JSON after one space.
#[test]
fn a_history_line_appends_arguments_only_when_present() {
    let history = [
        assistant_call("list", None),
        assistant_call("read", Some(r#"{ "path": "a.rs" }"#)),
    ];

    assert_eq!(
        history_lines(&history),
        ["  → list", "  → read {\"path\":\"a.rs\"}"]
    );
}

#[test]
fn history_keeps_only_the_last_ten_lines() {
    let history: Vec<Message> = (0..25)
        .map(|index| assistant_call(&format!("tool{index}"), None))
        .collect();

    let expected: Vec<String> = (15..25).map(|index| format!("  → tool{index}")).collect();
    assert_eq!(history_lines(&history), expected);

    let eleven: Vec<Message> = history[..11].to_vec();
    let expected: Vec<String> = (1..11).map(|index| format!("  → tool{index}")).collect();
    assert_eq!(history_lines(&eleven), expected);
}

#[test]
fn count_running_counts_only_running_tasks() {
    let tasks = Tasks::new();
    assert_eq!(count_running(&tasks), 0);

    for _ in 0..3 {
        tasks.add(Task::default(), None, None).expect("add");
    }
    assert_eq!(count_running(&tasks), 0);
    tasks.mark_running("t1", at(1));
    tasks.mark_running("t2", at(2));

    assert_eq!(count_running(&tasks), 2);
}

/// A queued task shows its activity; a finished task does not, because its
/// final status already says what it is doing.
#[tokio::test]
async fn agent_status_detail_shows_activity_only_for_a_non_final_task() {
    let provider = FakeProvider::new();
    let tasks = Arc::new(Tasks::new());
    let runner = runner(test_config(&provider, &tasks, Vec::new()));
    tasks.add(Task::default(), None, None).expect("add");
    tasks.add(Task::default(), None, None).expect("add");
    tasks.finish("t2", TaskStatus::Succeeded, at(10), "all done", "");
    let tool = tool_named(&runner, "agent_status");

    let queued = run(tool.as_ref(), r#"{"task_id":"t1"}"#).await;
    let finished = run(tool.as_ref(), r#"{"task_id":"t2"}"#).await;

    assert!(!queued.is_error, "{}", queued.content);
    assert_eq!(
        queued.content,
        "t1   (default)  queued\nmodel_source: unknown\n\
         activity: queued (last tool is historical; unchanged counters do not prove a stall)"
    );
    assert!(!finished.is_error, "{}", finished.content);
    assert_eq!(
        finished.content,
        format!(
            "t2   (default)  succeeded     0s{}0 tokens\nmodel_source: unknown\nresult:\nall done",
            " ".repeat(12)
        )
    );
}
