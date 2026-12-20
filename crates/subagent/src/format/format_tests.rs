//! The queued-task columns and the singular tool count.

use super::*;
use chrono::TimeDelta;

#[test]
fn a_queued_task_has_empty_elapsed_tools_and_detail_columns() {
    let now = Utc::now();
    let queued = Task {
        id: "t3".into(),
        prompt: "check the build".into(),
        // A queued task is never started; the columns ignore stale fields.
        tool_calls: 2,
        last_tool: "bash".into(),
        ..Task::default()
    };

    assert_eq!(task_elapsed(&queued, now), "");
    assert_eq!(task_tools_column(&queued), "");
    assert_eq!(task_detail(&queued), "");
    assert_eq!(
        task_line(&queued, now),
        // Padding after "queued": 3 (status width 9), then 1 + 6 (elapsed),
        // 1 + 9 (tools), 2 + 24 (detail) and 1 before the label.
        format!("t3   (default)  queued{}check the build", " ".repeat(47))
    );
}

#[test]
fn one_tool_call_is_spelled_singular() {
    let now = Utc::now();
    let mut running = Task {
        id: "t1".into(),
        status: TaskStatus::Running,
        started_at: Some(now - TimeDelta::seconds(5)),
        tool_calls: 1,
        ..Task::default()
    };

    assert_eq!(task_tools_column(&running), "1 tool");
    running.tool_calls = 0;
    assert_eq!(task_tools_column(&running), "0 tools");
    running.tool_calls = 2;
    assert_eq!(task_tools_column(&running), "2 tools");
}
