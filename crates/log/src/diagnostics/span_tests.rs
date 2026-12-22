//! Records that spans, scopes and the log write: the start phase of each
//! operation kind, the elapsed time, abandonment when a span is dropped,
//! prompt-prefix records, send attempts and retries, the goal-stop record and
//! the final `process_stopped` record.
use super::*;
use otto_core::diagnostics::{HttpErrorBody, HttpFailure, PrefixChange, PromptPrefix};

fn rows(home: &Path) -> Vec<Value> {
    let mut rows = Vec::new();
    for entry in std::fs::read_dir(home.join(".otto/logs"))
        .unwrap()
        .flatten()
    {
        if entry.file_name().to_string_lossy().ends_with(".jsonl") {
            let text = std::fs::read_to_string(entry.path()).unwrap();
            rows.extend(
                text.lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap()),
            );
        }
    }
    rows
}

fn operation_rows(home: &Path, operation: &str) -> Vec<Value> {
    rows(home)
        .into_iter()
        .filter(|row| row["operation_id"] == operation)
        .collect()
}

#[test]
fn dropping_the_log_writes_process_stopped_as_the_last_record() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    log.write(json!({"schema_version": 1, "event": "sample"}));
    drop(log);

    let rows = rows(home.path());
    let events: Vec<_> = rows.iter().map(|row| row["event"].clone()).collect();
    assert_eq!(events, ["process_started", "sample", "process_stopped"]);
    assert_eq!(rows[2]["schema_version"], 1);
    assert_eq!(rows[2]["version"], "test");
}

/// A turn starts `active`, a tool `tool_operation`, and every other kind
/// `starting` (the phase before a provider request is sent).
#[test]
fn operation_started_records_the_initial_phase_of_each_kind() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    let scope = log.scope("session-a", "", Redactor::new(&[]));
    let turn = scope.start(Kind::Turn, "op_turn", None, "chatgpt", "model");
    let tool = scope.start(Kind::Tool, "op_tool", Some("bash"), "", "");
    let provider = scope.start(Kind::Provider, "op_provider", None, "chatgpt", "model");
    let compaction = scope.start(Kind::Compaction, "op_compaction", None, "chatgpt", "model");

    let rows = rows(home.path());
    for (operation, kind, phase) in [
        ("op_turn", "turn", "active"),
        ("op_tool", "tool", "tool_operation"),
        ("op_provider", "provider", "starting"),
        ("op_compaction", "compaction", "starting"),
    ] {
        let started = rows
            .iter()
            .find(|row| row["event"] == "operation_started" && row["operation_id"] == operation)
            .unwrap();
        assert_eq!(started["kind"], kind, "{operation}");
        assert_eq!(started["phase"], phase, "{operation}");
    }
    drop((turn, tool, provider, compaction));
}

/// `goal_stop_persist_failed` writes one record per call. A task scope adds its
/// task id; the session scope (empty task id) writes no `task_id` field.
#[test]
fn goal_stop_persist_failed_writes_the_task_id_only_for_a_task_scope() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    let scope = log.scope("session-a", "", Redactor::new(&[]));
    scope.goal_stop_persist_failed();
    scope.for_task("task-9").unwrap().goal_stop_persist_failed();

    let rows: Vec<_> = rows(home.path())
        .into_iter()
        .filter(|row| row["event"] == "goal_stop_persist_failed")
        .collect();
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(row["schema_version"], 1);
        assert_eq!(row["session_id"], "session-a");
    }
    assert!(rows[0].get("task_id").is_none(), "{}", rows[0]);
    assert_eq!(rows[1]["task_id"], "task-9");
}

/// `elapsed_ms` and `last_activity_ms` are the milliseconds since the span
/// started, measured on a monotonic clock.
#[test]
fn elapsed_ms_measures_the_time_since_the_span_started() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    let scope = log.scope("session-a", "", Redactor::new(&[]));
    let before = Instant::now();
    let observer = scope.start(Kind::Provider, "op_elapsed", None, "chatgpt", "model");
    std::thread::sleep(Duration::from_millis(20));
    observer.activity(Phase::Sending, 0, None);
    log.heartbeat();
    let upper = u64::try_from(before.elapsed().as_millis()).unwrap();

    let rows = operation_rows(home.path(), "op_elapsed");
    let sending = rows.iter().find(|row| row["event"] == "activity").unwrap();
    let heartbeat = rows.iter().find(|row| row["event"] == "heartbeat").unwrap();
    for row in [sending, heartbeat] {
        let elapsed = row["elapsed_ms"].as_u64().unwrap();
        assert!(
            (20..=upper).contains(&elapsed),
            "elapsed_ms {elapsed}, bound 20..={upper}"
        );
    }
    let activity = sending["last_activity_ms"].as_u64().unwrap();
    assert!(
        (20..=upper).contains(&activity),
        "last_activity_ms {activity}"
    );
    assert_eq!(heartbeat["last_activity_ms"], activity);
    drop(observer);
}

/// A span dropped without `finish` writes one `operation_abandoned` record and
/// leaves the active set; a finished span writes none when it is dropped.
#[test]
fn dropping_an_unsettled_span_writes_one_abandoned_record() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    let scope = log.scope("session-a", "", Redactor::new(&[]));
    let dropped = scope.start(Kind::Tool, "op_dropped", Some("bash"), "", "");
    let settled = scope.start(Kind::Tool, "op_settled", Some("read"), "", "");
    settled.finish(Finish {
        status: "ok",
        outcome: None,
        attempts: None,
        usage: None,
        cached_input_tokens_present: None,
        error_class: None,
    });
    assert_eq!(log.active.lock().unwrap().len(), 1);
    drop(settled);
    drop(dropped);
    assert!(log.active.lock().unwrap().is_empty());

    let abandoned: Vec<_> = operation_rows(home.path(), "op_dropped")
        .into_iter()
        .filter(|row| row["event"] == "operation_abandoned")
        .collect();
    assert_eq!(abandoned.len(), 1);
    assert_eq!(abandoned[0]["tool"], "bash");
    assert_eq!(abandoned[0]["phase"], "tool_operation");
    assert!(abandoned[0]["finish"].is_null());
    let settled_events: Vec<_> = operation_rows(home.path(), "op_settled")
        .into_iter()
        .map(|row| row["event"].clone())
        .collect();
    assert_eq!(settled_events, ["operation_started", "operation_finished"]);
}

#[test]
fn a_span_is_a_prefix_sink_that_writes_prompt_prefix_records() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    let scope = log
        .scope("session-a", "", Redactor::new(&[]))
        .for_task("task-1")
        .unwrap();
    let observer = scope.start(Kind::Provider, "op_prefix", None, "chatgpt", "model");
    let sink = observer
        .prefix_sink()
        .expect("a span accepts prompt prefixes");
    sink.observe_prefix(PromptPrefix {
        change: PrefixChange::Append,
        matching_input_items: 3,
        matching_input_bytes: 120,
        input_items: 4,
    });

    let rows: Vec<_> = rows(home.path())
        .into_iter()
        .filter(|row| row["event"] == "prompt_prefix")
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["schema_version"], 1);
    assert_eq!(rows[0]["session_id"], "session-a");
    assert_eq!(rows[0]["task_id"], "task-1");
    assert_eq!(rows[0]["operation_id"], "op_prefix");
    assert_eq!(
        rows[0]["prefix"],
        json!({"change": "append", "matching_input_items": 3,
            "matching_input_bytes": 120, "input_items": 4})
    );
    drop(observer);
}

#[test]
fn http_failure_is_correlated_with_the_operation_and_attempt() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    let scope = log.scope("session-a", "task-1", Redactor::new(&[]));
    let observer = scope.start(Kind::Provider, "op_http", None, "chatgpt", "example-model");
    observer.activity(Phase::Sending, 0, None);
    observer.activity(Phase::Headers, 0, Some(401));
    // The authorization refresh path re-sends without emitting a retry event.
    observer.activity(Phase::Sending, 0, None);
    observer.activity(Phase::Headers, 0, Some(400));
    observer.http_failure(HttpFailure {
        status: 400,
        body: HttpErrorBody::Classified,
        error_type: None,
        code: Some("model_not_found"),
        param: Some("model"),
        remote_compaction: false,
    });

    let rows = operation_rows(home.path(), "op_http");
    let row = rows
        .iter()
        .find(|row| row["event"] == "provider_http_failure")
        .unwrap();
    assert_eq!(row["session_id"], "session-a");
    assert_eq!(row["span_id"], rows[0]["span_id"]);
    assert_eq!(row["task_id"], "task-1");
    assert_eq!(row["provider"], "chatgpt");
    assert_eq!(row["model"], "example-model");
    assert_eq!(row["attempt"], 2);
    assert_eq!(
        row["http_failure"],
        json!({
            "status": 400, "body": "classified", "code": "model_not_found", "param": "model",
            "remote_compaction": false,
        })
    );
}

/// Each `Sending` writes an `activity` record with the attempt number (1, or
/// the number a retry announced) and clears the previous attempt's HTTP status
/// and retry delay. A retry writes `provider_retry` in the `retry_wait` phase.
#[test]
fn sending_records_the_attempt_and_a_retry_announces_the_next_one() {
    let home = tempfile::tempdir().unwrap();
    let log = Log::open(home.path(), "test").unwrap();
    let scope = log.scope("session-a", "", Redactor::new(&[]));
    let observer = scope.start(Kind::Provider, "op_send", None, "chatgpt", "model");
    observer.activity(Phase::Sending, 0, None);
    observer.activity(Phase::Headers, 0, Some(503));
    observer.retry(2, 750, RetryReason::ServerOverloaded);
    observer.activity(Phase::Sending, 0, None);

    let rows = operation_rows(home.path(), "op_send");
    let steps: Vec<_> = rows
        .iter()
        .map(|row| (row["event"].clone(), row["phase"].clone()))
        .collect();
    assert_eq!(
        steps,
        [
            (json!("operation_started"), json!("starting")),
            (json!("activity"), json!("sending")),
            (json!("activity"), json!("headers")),
            (json!("provider_retry"), json!("retry_wait")),
            (json!("activity"), json!("sending")),
        ]
    );
    let (first, headers, retry, second) = (&rows[1], &rows[2], &rows[3], &rows[4]);
    assert_eq!(first["attempt"], 1);
    assert!(first["http_status"].is_null());
    assert_eq!(headers["http_status"], 503);
    assert_eq!(retry["attempt"], 1);
    assert_eq!(retry["next_attempt"], 2);
    assert_eq!(retry["retry_delay_ms"], 750);
    assert_eq!(retry["last_retry_reason"], "server_overloaded");
    assert_eq!(retry["http_status"], 503);
    assert_eq!(second["attempt"], 2);
    assert!(second["next_attempt"].is_null());
    assert!(second["http_status"].is_null());
    assert!(second["retry_delay_ms"].is_null());
    assert_eq!(second["last_retry_reason"], "server_overloaded");
    drop(observer);
}
