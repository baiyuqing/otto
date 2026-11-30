use super::*;
use tempfile::TempDir;

const T0: &str = "2026-01-01T00:00:00Z";

fn database() -> (TempDir, std::path::PathBuf, Connection) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workflows.db");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE workflow_runs(id TEXT PRIMARY KEY,workflow TEXT,workspace TEXT,
            model TEXT,input TEXT,forked_from_run_id TEXT,status TEXT,created_at TEXT,
            updated_at TEXT);
         CREATE TABLE workflow_steps(run_id TEXT,id TEXT,position INTEGER,kind TEXT,
            needs_json TEXT,agent TEXT,status TEXT,attempt INTEGER,error TEXT,
            source_run_id TEXT);
         CREATE TABLE workflow_attempts(run_id TEXT,step_id TEXT,attempt INTEGER,
            started_at TEXT,finished_at TEXT);
         CREATE TABLE workflow_requests(run_id TEXT,step_id TEXT,created_at TEXT,
            responded_at TEXT);",
        )
        .unwrap();
    (directory, path, connection)
}

fn run_at(connection: &Connection, id: &str, workspace: &str, status: &str, created: &str) {
    connection
        .execute(
            "INSERT INTO workflow_runs VALUES (?1,'review',?2,'model','input',NULL,?3,?4,?4)",
            params![id, workspace, status, created],
        )
        .unwrap();
}

fn run_row(connection: &Connection, id: &str, workspace: &str, status: &str) {
    run_at(connection, id, workspace, status, T0);
}

fn step(connection: &Connection, id: &str, position: i64, status: &str, needs: &str) {
    connection
        .execute(
            "INSERT INTO workflow_steps VALUES
             ('run',?1,?2,'agent',?3,'reviewer',?4,2,'diagnostic',NULL)",
            params![id, position, needs, status],
        )
        .unwrap();
}

fn detail(path: &Path, id: &str) -> RunDetail {
    run(path, "a", id).unwrap().unwrap()
}

#[test]
fn absent_is_default_without_creating_anything_and_failures_are_errors() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing").join("workflows.db");
    assert_eq!(runs(&missing, "a", 100).unwrap(), RunList::default());
    assert_eq!(run(&missing, "a", "x").unwrap(), None);
    assert!(!missing.parent().unwrap().exists());
    assert!(runs(directory.path(), "a", 100).is_err());
    let invalid = directory.path().join("bad.db");
    std::fs::write(&invalid, b"not a database").unwrap();
    assert!(runs(&invalid, "a", 100).is_err());
    assert!(run(&invalid, "a", "x").is_err());
    let empty = directory.path().join("empty.db");
    std::fs::write(&empty, b"").unwrap();
    assert!(runs(&empty, "a", 100).is_err());
    let unrelated = directory.path().join("unrelated.db");
    drop(Connection::open(&unrelated).unwrap());
    assert!(runs(&unrelated, "a", 0).is_err());
}

#[test]
fn list_isolates_workspaces_copies_statuses_and_counts_whole_workspace() {
    let (_directory, path, connection) = database();
    for status in [
        "running",
        "waiting",
        "paused",
        "canceling",
        "succeeded",
        "failed",
        "canceled",
    ] {
        run_row(&connection, status, "a", status);
    }
    run_row(&connection, "foreign", "b", "running");
    let list = runs(&path, "a", 100).unwrap();
    assert_eq!((list.running, list.waiting, list.truncated), (1, 1, false));
    assert_eq!(list.runs.len(), 7);
    assert!(list.runs.iter().all(|run| run.id != "foreign"));
    assert!(list.runs.iter().any(|run| run.status == "canceling"));
    let other = runs(&path, "b", 100).unwrap();
    assert_eq!((other.running, other.waiting, other.runs.len()), (1, 0, 1));
    assert_eq!(runs(&path, "absent", 100).unwrap(), RunList::default());
}

#[test]
fn list_is_newest_first_truncates_and_limit_zero_returns_counts_only() {
    let (_directory, path, connection) = database();
    for index in 0..5 {
        let status = if index == 0 { "waiting" } else { "running" };
        run_at(
            &connection,
            &format!("run-{index}"),
            "a",
            status,
            &format!("2026-01-01T00:00:0{index}Z"),
        );
    }
    let list = runs(&path, "a", 3).unwrap();
    let ids: Vec<_> = list.runs.iter().map(|run| run.id.as_str()).collect();
    assert_eq!(ids, ["run-4", "run-3", "run-2"]);
    // Counts cover runs beyond the returned page.
    assert_eq!((list.running, list.waiting, list.truncated), (4, 1, true));
    assert!(!runs(&path, "a", 5).unwrap().truncated);
    let none = runs(&path, "a", 0).unwrap();
    assert!(none.runs.is_empty());
    assert_eq!((none.running, none.waiting, none.truncated), (4, 1, true));
    assert_eq!(runs(&path, "empty", 0).unwrap(), RunList::default());
}

#[test]
fn run_elapsed_uses_updated_at_when_terminal_and_now_otherwise() {
    let (_directory, path, connection) = database();
    for status in [
        "succeeded",
        "failed",
        "canceled",
        "running",
        "waiting",
        "paused",
    ] {
        run_row(&connection, status, "a", status);
    }
    connection
        .execute_batch("UPDATE workflow_runs SET updated_at='2026-01-01T00:01:30Z'")
        .unwrap();
    for status in ["succeeded", "failed", "canceled"] {
        let summary = detail(&path, status).summary;
        assert_eq!(summary.elapsed_secs, 90, "{status}");
        assert_eq!(summary.created_at, T0);
    }
    // Active statuses ignore updated_at and measure to the present; the
    // creation time is in 2026, so the value is far above the 90 s update.
    for status in ["running", "waiting", "paused"] {
        assert!(detail(&path, status).summary.elapsed_secs > 90, "{status}");
    }
    // The list reports the same values.
    let list = runs(&path, "a", 100).unwrap();
    let failed = list.runs.iter().find(|run| run.id == "failed").unwrap();
    assert_eq!(failed.elapsed_secs, 90);
    // A terminal run whose update precedes its creation reports 0.
    connection
        .execute_batch("UPDATE workflow_runs SET updated_at='2025-12-31T23:59:00Z'")
        .unwrap();
    assert_eq!(detail(&path, "failed").summary.elapsed_secs, 0);
}

#[test]
fn nodes_preserve_columns_order_dependencies_and_current_attempt_timing() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "waiting");
    step(&connection, "second", 1, "interrupted", "[\"first\"]");
    step(&connection, "first", 0, "succeeded", "[]");
    connection
        .execute_batch(
            "INSERT INTO workflow_attempts VALUES ('run','first',1,'invalid','invalid');
         INSERT INTO workflow_attempts VALUES
            ('run','first',2,'2026-01-01T00:00:00Z','2026-01-01T00:00:12Z');",
        )
        .unwrap();
    let detail = detail(&path, "run");
    assert_eq!(detail.summary.status, "waiting");
    assert_eq!(detail.steps[0].id, "first");
    assert_eq!(detail.steps[0].kind, "agent");
    assert_eq!(detail.steps[0].status, "succeeded");
    assert_eq!(detail.steps[0].attempt, 2);
    assert_eq!(detail.steps[0].started_at.as_deref(), Some(T0));
    assert_eq!(
        detail.steps[0].finished_at.as_deref(),
        Some("2026-01-01T00:00:12Z")
    );
    assert_eq!(detail.steps[0].elapsed_secs, Some(12));
    assert!(!detail.steps[0].reused);
    assert_eq!(detail.steps[1].needs, ["first"]);
    assert_eq!(detail.steps[1].status, "interrupted");
    let encoded = serde_json::to_string(&detail).unwrap();
    assert_eq!(serde_json::from_str::<RunDetail>(&encoded).unwrap(), detail);
}

#[test]
fn step_without_end_grows_only_while_running_or_waiting() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "running");
    for (position, status) in ["running", "waiting", "interrupted", "failed"]
        .into_iter()
        .enumerate()
    {
        step(&connection, status, position as i64, status, "[]");
    }
    connection
        .execute_batch("INSERT INTO workflow_attempts SELECT run_id,id,2,'2026-01-01T00:00:00Z',NULL FROM workflow_steps")
        .unwrap();
    let steps = detail(&path, "run").steps;
    assert!(steps[0].elapsed_secs.unwrap() > 1_000_000);
    assert!(steps[1].elapsed_secs.unwrap() > 1_000_000);
    // The interrupted attempt has no end and must not grow with the clock.
    assert_eq!(steps[2].elapsed_secs, None);
    assert_eq!(steps[3].elapsed_secs, None);
    assert_eq!(steps[2].started_at.as_deref(), Some(T0));
    assert_eq!(steps[2].finished_at, None);
}

#[test]
fn approval_step_interval_comes_from_its_request() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "waiting");
    connection
        .execute_batch(
            "INSERT INTO workflow_steps VALUES
               ('run','gate',0,'approval','[]','',  'succeeded',0,'',NULL),
               ('run','open',1,'approval','[]','','waiting',0,'',NULL);
             INSERT INTO workflow_requests VALUES
               ('run','gate','2026-01-01T00:00:00Z','2026-01-01T00:05:00Z'),
               ('run','open','2026-01-01T00:00:00Z',NULL);
             INSERT INTO workflow_attempts VALUES
               ('run','gate',0,'2030-01-01T00:00:00Z','2030-01-01T00:00:01Z');",
        )
        .unwrap();
    let steps = detail(&path, "run").steps;
    assert_eq!(steps[0].kind, "approval");
    assert_eq!(steps[0].started_at.as_deref(), Some(T0));
    assert_eq!(steps[0].elapsed_secs, Some(300));
    assert!(steps[1].elapsed_secs.unwrap() > 1_000_000);
    assert_eq!(steps[1].finished_at, None);
}

#[test]
fn reused_steps_and_run_fields_are_reported() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "succeeded");
    step(&connection, "own", 0, "succeeded", "[]");
    step(&connection, "copied", 1, "succeeded", "[]");
    connection
        .execute_batch(
            "UPDATE workflow_steps SET source_run_id='older' WHERE id='copied';
             UPDATE workflow_runs SET forked_from_run_id='older',model='m-1'",
        )
        .unwrap();
    let detail = detail(&path, "run");
    assert!(!detail.steps[0].reused);
    assert!(detail.steps[1].reused);
    assert_eq!(detail.model, "m-1");
    assert_eq!(detail.forked_from_run_id.as_deref(), Some("older"));
    assert_eq!(detail.input, "input");
    assert!(!detail.input_truncated);
}

#[test]
fn input_is_cut_at_512_characters_and_flagged() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "paused");
    for (length, truncated) in [(511, false), (512, false), (513, true), (10_000, true)] {
        connection
            .execute(
                "UPDATE workflow_runs SET input=?1",
                params!["界".repeat(length)],
            )
            .unwrap();
        let detail = detail(&path, "run");
        assert_eq!(detail.input.chars().count(), length.min(512));
        assert_eq!(detail.input_truncated, truncated, "{length}");
    }
}

#[test]
fn unknown_run_and_foreign_run_are_absent() {
    let (_directory, path, connection) = database();
    run_row(&connection, "own", "a", "running");
    run_row(&connection, "foreign", "b", "running");
    assert!(run(&path, "a", "own").unwrap().is_some());
    assert_eq!(run(&path, "a", "foreign").unwrap(), None);
    assert_eq!(run(&path, "a", "unknown").unwrap(), None);
}

#[test]
fn bounds_and_corruption_never_masquerade_as_empty_results() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "paused");
    step(&connection, "step", 0, "pending", "[]");
    connection
        .execute(
            "UPDATE workflow_steps SET error=?1",
            params!["界".repeat(10_000)],
        )
        .unwrap();
    assert_eq!(
        detail(&path, "run").steps[0].error.chars().count(),
        DIAGNOSTIC_LIMIT
    );
    for invalid in ["not json", "{}", "[1]"] {
        connection
            .execute("UPDATE workflow_steps SET needs_json=?1", params![invalid])
            .unwrap();
        assert!(run(&path, "a", "run").is_err());
    }
    connection
        .execute_batch("UPDATE workflow_steps SET needs_json='[]',attempt=-1")
        .unwrap();
    assert!(run(&path, "a", "run").is_err());
    connection
        .execute_batch("UPDATE workflow_steps SET attempt=4294967296")
        .unwrap();
    assert!(run(&path, "a", "run").is_err());
    connection
        .execute_batch("UPDATE workflow_steps SET attempt=0")
        .unwrap();
    for column in ["workflow", "model"] {
        connection
            .execute(
                &format!("UPDATE workflow_runs SET {column}=?1"),
                params!["x".repeat(257)],
            )
            .unwrap();
        assert!(run(&path, "a", "run").is_err(), "{column}");
        assert!(column != "workflow" || runs(&path, "a", 10).is_err());
        connection
            .execute_batch(&format!("UPDATE workflow_runs SET {column}='ok'"))
            .unwrap();
    }
    connection
        .execute_batch("UPDATE workflow_runs SET created_at='yesterday'")
        .unwrap();
    assert!(runs(&path, "a", 10).is_err());
    // Counts alone do not read the timestamp.
    assert_eq!(runs(&path, "a", 0).unwrap().runs.len(), 0);
}

#[test]
fn observer_does_not_write_migrate_or_recover_and_can_read_with_live_writer() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "running");
    step(&connection, "step", 0, "running", "[]");
    connection.pragma_update("user_version", 77).unwrap();
    // An active WAL writer must not prevent observation of committed data.
    let transaction = connection.unchecked_transaction().unwrap();
    connection
        .execute_batch("UPDATE workflow_runs SET status='failed'")
        .unwrap();
    assert_eq!(runs(&path, "a", 10).unwrap().runs[0].status, "running");
    assert_eq!(runs(&path, "a", 0).unwrap().running, 1);
    drop(transaction);
    drop(connection);
    let before = std::fs::read(&path).unwrap();
    let permissions = std::fs::metadata(&path).unwrap().permissions();
    assert_eq!(detail(&path, "run").steps[0].status, "running");
    assert_eq!(runs(&path, "a", 0).unwrap().running, 1);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::metadata(&path).unwrap().permissions(), permissions);
    let read_only = Connection::open_read_only(&path).unwrap();
    assert_eq!(
        read_only
            .query_row("PRAGMA user_version", (), |row| row.get::<i64>(0))
            .unwrap(),
        77
    );
    assert!(
        read_only
            .execute_batch("UPDATE workflow_runs SET status='failed'")
            .is_err()
    );
}

#[test]
fn unknown_statuses_are_not_interpreted_and_bad_timestamps_fail() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "future-run-status");
    step(&connection, "step", 0, "future-step-status", "[]");
    let detail = detail(&path, "run");
    assert_eq!(detail.summary.status, "future-run-status");
    assert_eq!(detail.steps[0].status, "future-step-status");
    let list = runs(&path, "a", 10).unwrap();
    assert_eq!((list.running, list.waiting), (0, 0));
    connection
        .execute_batch("INSERT INTO workflow_attempts VALUES ('run','step',2,'invalid',NULL)")
        .unwrap();
    assert!(run(&path, "a", "run").is_err());
    // An end before the start is reported as zero seconds, not an error.
    connection
        .execute_batch(
            "UPDATE workflow_attempts SET started_at='2026-01-01T00:00:12Z',
            finished_at='2026-01-01T00:00:00Z'",
        )
        .unwrap();
    assert_eq!(detail_of(&path).steps[0].elapsed_secs, Some(0));
}

fn detail_of(path: &Path) -> RunDetail {
    detail(path, "run")
}

#[test]
fn symbolic_links_are_not_treated_as_absent_or_followed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workflow.db");
    std::os::unix::fs::symlink("absent.db", &path).unwrap();
    assert!(runs(&path, "a", 10).is_err());
    assert!(run(&path, "a", "x").is_err());
}

#[test]
fn excess_steps_fail_instead_of_returning_a_partial_dag() {
    let (_directory, path, connection) = database();
    run_row(&connection, "run", "a", "running");
    for index in 0..=STEP_LIMIT {
        step(
            &connection,
            &format!("step-{index}"),
            index as i64,
            "pending",
            "[]",
        );
    }
    assert!(run(&path, "a", "run").is_err());
}
