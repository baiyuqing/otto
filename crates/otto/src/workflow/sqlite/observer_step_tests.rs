use super::*;
use tempfile::TempDir;

const T0: &str = "2026-01-01T00:00:00Z";

fn database() -> (TempDir, std::path::PathBuf, Connection) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workflows.db");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE workflow_runs(id TEXT PRIMARY KEY,workspace TEXT);
         CREATE TABLE workflow_steps(run_id TEXT,id TEXT,kind TEXT,status TEXT,attempt INTEGER,
            prompt TEXT,result TEXT,source_run_id TEXT,source_step_id TEXT,source_attempt INTEGER);
         CREATE TABLE workflow_attempts(run_id TEXT,step_id TEXT,attempt INTEGER,status TEXT,
            started_at TEXT,finished_at TEXT,error TEXT);
         CREATE TABLE workflow_requests(id TEXT,run_id TEXT,step_id TEXT,prompt TEXT,status TEXT,
            created_at TEXT,responded_at TEXT);
         CREATE TABLE workflow_events(seq INTEGER PRIMARY KEY,run_id TEXT,occurred_at TEXT,
            kind TEXT,step_id TEXT,status TEXT);
         INSERT INTO workflow_runs VALUES('run','a'),('theirs','b');",
        )
        .unwrap();
    (directory, path, connection)
}

fn add_step(connection: &Connection, run: &str, id: &str, prompt: &str, result: &str) {
    connection
        .execute(
            "INSERT INTO workflow_steps VALUES (?1,?2,'agent','failed',2,?3,?4,NULL,NULL,NULL)",
            params![run, id, prompt, result],
        )
        .unwrap();
}

fn add_attempt(connection: &Connection, attempt: i64, status: &str, end: Option<&str>) {
    connection
        .execute(
            "INSERT INTO workflow_attempts VALUES ('run','s',?1,?2,?3,?4,'boom')",
            params![attempt, status, T0, end],
        )
        .unwrap();
}

fn add_event(connection: &Connection, run: &str, step: &str) {
    connection
        .execute(
            "INSERT INTO workflow_events(run_id,occurred_at,kind,step_id,status)
             VALUES (?1,?2,'step_started',?3,'running')",
            params![run, T0, step],
        )
        .unwrap();
}

#[test]
fn step_is_scoped_to_the_workspace_and_absent_storage_is_none() {
    let (directory, path, connection) = database();
    add_step(&connection, "run", "s", "prompt", "result");
    add_step(&connection, "theirs", "t", "x", "y");
    let detail = step(&path, "a", "run", "s").unwrap().unwrap();
    assert_eq!((detail.run.as_str(), detail.step.as_str()), ("run", "s"));
    assert_eq!(
        (detail.kind.as_str(), detail.status.as_str()),
        ("agent", "failed")
    );
    assert_eq!(
        (detail.prompt.as_str(), detail.result.as_str()),
        ("prompt", "result")
    );
    assert_eq!(detail.attempt, 2);
    assert!(step(&path, "a", "theirs", "t").unwrap().is_none());
    assert!(step(&path, "a", "run", "t").unwrap().is_none());
    assert!(step(&path, "a", "run", "missing").unwrap().is_none());
    assert!(step(&path, "b", "run", "s").unwrap().is_none());
    let missing = directory.path().join("missing").join("workflows.db");
    assert!(step(&missing, "a", "run", "s").unwrap().is_none());
    assert!(events(&missing, "a", "run", 0, 10).unwrap().is_none());
    assert!(!missing.parent().unwrap().exists());
}

#[test]
fn excerpts_cut_at_2048_characters_and_flag_truncation() {
    let (_directory, path, connection) = database();
    let exact = "é".repeat(2048);
    let long = "é".repeat(2049);
    add_step(&connection, "run", "s", &exact, &long);
    let detail = step(&path, "a", "run", "s").unwrap().unwrap();
    assert_eq!(detail.prompt, exact);
    assert!(!detail.prompt_truncated);
    assert_eq!(detail.result, exact);
    assert!(detail.result_truncated);
    connection
        .execute(
            "INSERT INTO workflow_requests VALUES ('req','run','s',?1,'pending',?2,NULL)",
            params![long, T0],
        )
        .unwrap();
    let approval = step(&path, "a", "run", "s")
        .unwrap()
        .unwrap()
        .approval
        .unwrap();
    assert_eq!(approval.prompt, exact);
    assert!(approval.prompt_truncated);
    assert_eq!(approval.id, "req");
    assert_eq!(approval.status, "pending");
    assert_eq!(approval.responded_at, None);
    add_attempt(&connection, 1, "failed", Some(T0));
    connection
        .execute("UPDATE workflow_attempts SET error=?1", params![long])
        .unwrap();
    let attempt = &step(&path, "a", "run", "s").unwrap().unwrap().attempts[0];
    assert_eq!(attempt.error, exact);
}

#[test]
fn attempts_and_step_events_keep_the_newest_64_in_ascending_order() {
    let (_directory, path, connection) = database();
    add_step(&connection, "run", "s", "p", "r");
    for attempt in 1..=64 {
        add_attempt(&connection, attempt, "failed", Some(T0));
        add_event(&connection, "run", "s");
    }
    let detail = step(&path, "a", "run", "s").unwrap().unwrap();
    assert_eq!(
        (detail.attempts.len(), detail.attempts_truncated),
        (64, false)
    );
    assert_eq!((detail.events.len(), detail.events_truncated), (64, false));
    add_attempt(&connection, 65, "failed", Some(T0));
    add_event(&connection, "run", "s");
    // Events of other steps and runs are not part of this step.
    add_event(&connection, "run", "other");
    add_event(&connection, "theirs", "s");
    let detail = step(&path, "a", "run", "s").unwrap().unwrap();
    assert!(detail.attempts_truncated && detail.events_truncated);
    let numbers: Vec<_> = detail
        .attempts
        .iter()
        .map(|attempt| attempt.attempt)
        .collect();
    assert_eq!(numbers, (2..=65).collect::<Vec<_>>());
    assert_eq!(detail.events.len(), 64);
    assert!(
        detail
            .events
            .windows(2)
            .all(|pair| pair[0].seq < pair[1].seq)
    );
    assert!(detail.events.iter().all(|event| event.step_id == "s"));
    assert_eq!(detail.events[63].seq, 65);
}

#[test]
fn attempt_elapsed_grows_only_while_the_attempt_is_running() {
    let (_directory, path, connection) = database();
    add_step(&connection, "run", "s", "p", "r");
    connection
        .execute_batch(
            "INSERT INTO workflow_attempts VALUES
              ('run','s',1,'succeeded','2026-01-01T00:00:00Z','2026-01-01T00:01:30Z',''),
              ('run','s',2,'interrupted','2026-01-01T00:00:00Z',NULL,''),
              ('run','s',3,'running','2026-01-01T00:00:00Z',NULL,''),
              ('run','s',4,'failed','2026-01-01T00:02:00Z','2026-01-01T00:01:00Z','');",
        )
        .unwrap();
    let attempts = step(&path, "a", "run", "s").unwrap().unwrap().attempts;
    assert_eq!(attempts[0].elapsed_secs, Some(90));
    assert_eq!(attempts[1].elapsed_secs, None);
    assert!(attempts[2].elapsed_secs.unwrap() > 86_400);
    assert_eq!(attempts[3].elapsed_secs, Some(0));
    assert_eq!(attempts[1].finished_at, None);
}

#[test]
fn source_is_set_only_when_the_step_was_reused() {
    let (_directory, path, connection) = database();
    add_step(&connection, "run", "s", "p", "r");
    assert!(
        step(&path, "a", "run", "s")
            .unwrap()
            .unwrap()
            .source
            .is_none()
    );
    connection
        .execute_batch(
            "UPDATE workflow_steps SET source_run_id='old',source_step_id='os',source_attempt=3",
        )
        .unwrap();
    let source = step(&path, "a", "run", "s")
        .unwrap()
        .unwrap()
        .source
        .unwrap();
    assert_eq!(
        source,
        StepSource {
            run_id: "old".into(),
            step_id: "os".into(),
            attempt: Some(3)
        }
    );
}

#[test]
fn oversized_identifiers_and_invalid_timestamps_fail_the_read() {
    let (_directory, path, connection) = database();
    add_step(&connection, "run", "s", "p", "r");
    connection
        .execute_batch(
            "INSERT INTO workflow_attempts VALUES ('run','s',1,'failed','not a time',NULL,'')",
        )
        .unwrap();
    assert!(step(&path, "a", "run", "s").is_err());
    connection
        .execute_batch("DELETE FROM workflow_attempts")
        .unwrap();
    assert!(step(&path, "a", "run", "s").is_ok());
    connection
        .execute(
            "UPDATE workflow_steps SET kind=?1",
            params!["k".repeat(257)],
        )
        .unwrap();
    assert!(step(&path, "a", "run", "s").is_err());
}

#[test]
fn events_page_by_seq_and_report_more() {
    let (_directory, path, connection) = database();
    for index in 0..5 {
        add_event(&connection, "run", if index % 2 == 0 { "" } else { "s" });
    }
    add_event(&connection, "theirs", "");
    let first = events(&path, "a", "run", 0, 2).unwrap().unwrap();
    let seqs: Vec<_> = first.events.iter().map(|event| event.seq).collect();
    assert_eq!(seqs, [1, 2]);
    assert_eq!((first.next_after, first.more), (2, true));
    assert_eq!(first.events[0].step_id, "");
    assert_eq!(first.events[1].step_id, "s");
    let second = events(&path, "a", "run", first.next_after, 2)
        .unwrap()
        .unwrap();
    assert_eq!(
        second
            .events
            .iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>(),
        [3, 4]
    );
    assert_eq!((second.next_after, second.more), (4, true));
    let last = events(&path, "a", "run", 4, 2).unwrap().unwrap();
    assert_eq!(last.events.len(), 1);
    assert_eq!((last.next_after, last.more), (5, false));
    let exact = events(&path, "a", "run", 3, 2).unwrap().unwrap();
    assert_eq!(
        (exact.events.len(), exact.next_after, exact.more),
        (2, 5, false)
    );
    let empty = events(&path, "a", "run", 5, 2).unwrap().unwrap();
    assert_eq!(
        (empty.events.len(), empty.next_after, empty.more),
        (0, 5, false)
    );
    // `after` beyond the last event, and negative, behave as plain comparisons.
    assert_eq!(
        events(&path, "a", "run", 99, 2)
            .unwrap()
            .unwrap()
            .next_after,
        99
    );
    assert_eq!(
        events(&path, "a", "run", -5, 10)
            .unwrap()
            .unwrap()
            .events
            .len(),
        5
    );
}

#[test]
fn events_of_a_foreign_or_absent_run_are_none() {
    let (_directory, path, connection) = database();
    add_event(&connection, "theirs", "");
    assert!(events(&path, "a", "theirs", 0, 10).unwrap().is_none());
    assert!(events(&path, "a", "missing", 0, 10).unwrap().is_none());
    assert_eq!(
        events(&path, "b", "theirs", 0, 10)
            .unwrap()
            .unwrap()
            .events
            .len(),
        1
    );
}
