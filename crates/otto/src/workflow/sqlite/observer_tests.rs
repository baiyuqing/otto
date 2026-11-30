use super::*;
use tempfile::TempDir;

fn database() -> (TempDir, std::path::PathBuf, Connection) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workflows.db");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE workflow_runs(id TEXT PRIMARY KEY,workflow TEXT,workspace TEXT,
            status TEXT,created_at TEXT);
         CREATE TABLE workflow_steps(run_id TEXT,id TEXT,position INTEGER,needs_json TEXT,
            agent TEXT,status TEXT,attempt INTEGER,error TEXT);
         CREATE TABLE workflow_attempts(run_id TEXT,step_id TEXT,attempt INTEGER,
            started_at TEXT,finished_at TEXT);",
        )
        .unwrap();
    (directory, path, connection)
}

fn run(connection: &Connection, id: &str, workspace: &str, status: &str) {
    connection
        .execute(
            "INSERT INTO workflow_runs VALUES (?1,'review',?2,?3,?1)",
            params![id, workspace, status],
        )
        .unwrap();
}

fn step(connection: &Connection, id: &str, position: i64, status: &str, needs: &str) {
    connection
        .execute(
            "INSERT INTO workflow_steps VALUES ('run',?1,?2,?3,'reviewer',?4,2,'diagnostic')",
            params![id, position, needs, status],
        )
        .unwrap();
}

#[test]
fn absent_is_default_without_creating_anything_and_failures_are_errors() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing").join("workflows.db");
    assert_eq!(snapshot(&missing, "a", None).unwrap(), Snapshot::default());
    assert_eq!(activity(&missing, "a").unwrap(), Activity::default());
    assert!(!missing.parent().unwrap().exists());
    assert!(snapshot(directory.path(), "a", None).is_err());
    let invalid = directory.path().join("bad.db");
    std::fs::write(&invalid, b"not a database").unwrap();
    assert!(snapshot(&invalid, "a", None).is_err());
    assert!(activity(&invalid, "a").is_err());
    let empty = directory.path().join("empty.db");
    std::fs::write(&empty, b"").unwrap();
    assert!(snapshot(&empty, "a", None).is_err());
    let unrelated = directory.path().join("unrelated.db");
    drop(Connection::open(&unrelated).unwrap());
    assert!(activity(&unrelated, "a").is_err());
}

#[test]
fn workspace_isolation_exact_statuses_and_explicit_selection() {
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
        run(&connection, status, "a", status);
    }
    run(&connection, "foreign", "b", "running");
    assert_eq!(
        activity(&path, "a").unwrap(),
        Activity {
            running: 1,
            waiting: 1
        }
    );
    assert_eq!(
        activity(&path, "b").unwrap(),
        Activity {
            running: 1,
            waiting: 0
        }
    );
    assert_eq!(activity(&path, "absent").unwrap(), Activity::default());
    let snapshot = snapshot(&path, "a", Some("canceling")).unwrap();
    assert_eq!(snapshot.runs.len(), 7);
    assert!(snapshot.runs.iter().all(|run| run.id != "foreign"));
    assert_eq!(snapshot.selected.unwrap().summary.status, "canceling");
    assert!(
        super::snapshot(&path, "a", Some("foreign"))
            .unwrap()
            .selected
            .is_none()
    );
    assert!(
        super::snapshot(&path, "a", Some("unknown"))
            .unwrap()
            .selected
            .is_none()
    );
    assert_eq!(
        super::snapshot(&path, "absent", None).unwrap(),
        Snapshot::default()
    );
}

#[test]
fn default_selection_prioritizes_active_runs_beyond_bounded_history() {
    let (_directory, path, connection) = database();
    for index in 0..101 {
        run(&connection, &format!("recent-{index:03}"), "a", "succeeded");
    }
    run(&connection, "older-running", "a", "running");
    run(&connection, "older-waiting", "a", "waiting");

    let initial = snapshot(&path, "a", None).unwrap();
    assert_eq!(initial.runs.len(), RUN_LIMIT);
    assert!(!initial.runs.iter().any(|run| run.id == "older-waiting"));
    assert_eq!(initial.selected.unwrap().summary.id, "older-waiting");

    connection
        .execute(
            "UPDATE workflow_runs SET status='paused' WHERE id='older-waiting'",
            (),
        )
        .unwrap();
    assert_eq!(
        snapshot(&path, "a", None)
            .unwrap()
            .selected
            .unwrap()
            .summary
            .id,
        "older-running"
    );

    connection
        .execute(
            "UPDATE workflow_runs SET status='paused' WHERE id='older-running'",
            (),
        )
        .unwrap();
    let recent = snapshot(&path, "a", None).unwrap();
    assert_eq!(recent.selected.unwrap().summary.id, "recent-100");
    assert_eq!(
        snapshot(&path, "a", Some("recent-050"))
            .unwrap()
            .selected
            .unwrap()
            .summary
            .id,
        "recent-050"
    );
}

#[test]
fn nodes_preserve_columns_order_dependencies_and_current_attempt_timing() {
    let (_directory, path, connection) = database();
    run(&connection, "run", "a", "waiting");
    step(&connection, "second", 1, "interrupted", "[\"first\"]");
    step(&connection, "first", 0, "running", "[]");
    connection
        .execute_batch(
            "INSERT INTO workflow_attempts VALUES ('run','first',1,'invalid','invalid');
         INSERT INTO workflow_attempts VALUES
            ('run','first',2,'2026-01-01T00:00:00Z','2026-01-01T00:00:12Z');",
        )
        .unwrap();
    let detail = snapshot(&path, "a", None).unwrap().selected.unwrap();
    assert_eq!(detail.summary.status, "waiting");
    assert_eq!(detail.steps[0].id, "first");
    assert_eq!(detail.steps[0].status, "running");
    assert_eq!(detail.steps[0].attempt, 2);
    assert_eq!(detail.steps[0].elapsed_secs, Some(12));
    assert_eq!(detail.steps[1].needs, ["first"]);
    assert_eq!(detail.steps[1].status, "interrupted");
    assert_eq!(detail.steps[1].elapsed_secs, None);
    let encoded = serde_json::to_string(&detail).unwrap();
    assert_eq!(serde_json::from_str::<RunDetail>(&encoded).unwrap(), detail);
}

#[test]
fn summary_bound_does_not_bound_activity_or_explicit_selection() {
    let (_directory, path, connection) = database();
    for index in 0..105 {
        run(&connection, &format!("{index:03}"), "a", "running");
    }
    let snapshot = snapshot(&path, "a", Some("000")).unwrap();
    assert_eq!(snapshot.runs.len(), RUN_LIMIT);
    assert_eq!(snapshot.runs[0].id, "104");
    assert_eq!(snapshot.runs.last().unwrap().id, "005");
    assert_eq!(snapshot.selected.unwrap().summary.id, "000");
    assert_eq!(activity(&path, "a").unwrap().running, 105);
}

#[test]
fn bounds_and_corruption_never_masquerade_as_empty_results() {
    let (_directory, path, connection) = database();
    run(&connection, "run", "a", "paused");
    step(&connection, "step", 0, "pending", "[]");
    connection
        .execute(
            "UPDATE workflow_steps SET error=?1",
            params!["界".repeat(10_000)],
        )
        .unwrap();
    let snapshot = snapshot(&path, "a", None).unwrap();
    assert_eq!(
        snapshot.selected.unwrap().steps[0].error.chars().count(),
        DIAGNOSTIC_LIMIT
    );
    for invalid in ["not json", "{}", "[1]"] {
        connection
            .execute("UPDATE workflow_steps SET needs_json=?1", params![invalid])
            .unwrap();
        assert!(super::snapshot(&path, "a", None).is_err());
    }
    connection
        .execute_batch("UPDATE workflow_steps SET needs_json='[]',attempt=-1")
        .unwrap();
    assert!(super::snapshot(&path, "a", None).is_err());
    connection
        .execute_batch("UPDATE workflow_steps SET attempt=4294967296")
        .unwrap();
    assert!(super::snapshot(&path, "a", None).is_err());
    connection
        .execute_batch("UPDATE workflow_steps SET attempt=0")
        .unwrap();
    connection
        .execute(
            "UPDATE workflow_runs SET workflow=?1",
            params!["x".repeat(257)],
        )
        .unwrap();
    assert!(super::snapshot(&path, "a", None).is_err());
}

#[test]
fn observer_does_not_write_migrate_or_recover_and_can_read_with_live_writer() {
    let (_directory, path, connection) = database();
    run(&connection, "run", "a", "running");
    step(&connection, "step", 0, "running", "[]");
    connection.pragma_update("user_version", 77).unwrap();
    // An active WAL writer must not prevent observation of committed data.
    let transaction = connection.unchecked_transaction().unwrap();
    connection
        .execute_batch("UPDATE workflow_runs SET status='failed'")
        .unwrap();
    assert_eq!(
        snapshot(&path, "a", None).unwrap().runs[0].status,
        "running"
    );
    assert_eq!(activity(&path, "a").unwrap().running, 1);
    drop(transaction);
    drop(connection);
    let before = std::fs::read(&path).unwrap();
    let permissions = std::fs::metadata(&path).unwrap().permissions();
    assert_eq!(
        snapshot(&path, "a", None).unwrap().selected.unwrap().steps[0].status,
        "running"
    );
    assert_eq!(activity(&path, "a").unwrap().running, 1);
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
    run(&connection, "run", "a", "future-run-status");
    step(&connection, "step", 0, "future-step-status", "[]");
    let detail = snapshot(&path, "a", None).unwrap().selected.unwrap();
    assert_eq!(detail.summary.status, "future-run-status");
    assert_eq!(detail.steps[0].status, "future-step-status");
    assert_eq!(activity(&path, "a").unwrap(), Activity::default());
    connection
        .execute_batch("INSERT INTO workflow_attempts VALUES ('run','step',2,'invalid',NULL)")
        .unwrap();
    assert!(snapshot(&path, "a", None).is_err());
    connection
        .execute_batch(
            "UPDATE workflow_attempts SET started_at='2026-01-01T00:00:12Z',
            finished_at='2026-01-01T00:00:00Z'",
        )
        .unwrap();
    assert!(snapshot(&path, "a", None).is_err());
}

#[test]
fn symbolic_links_are_not_treated_as_absent_or_followed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workflow.db");
    std::os::unix::fs::symlink("absent.db", &path).unwrap();
    assert!(snapshot(&path, "a", None).is_err());
    assert!(activity(&path, "a").is_err());
}

#[test]
fn excess_steps_fail_instead_of_returning_a_partial_dag() {
    let (_directory, path, connection) = database();
    run(&connection, "run", "a", "running");
    for index in 0..=STEP_LIMIT {
        step(
            &connection,
            &format!("step-{index}"),
            index as i64,
            "pending",
            "[]",
        );
    }
    assert!(snapshot(&path, "a", None).is_err());
}
