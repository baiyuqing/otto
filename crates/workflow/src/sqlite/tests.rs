use super::*;
use crate::engine::{self, Attempt, Work};
use crate::store::{AttemptRecord, NewRun, Store, Submitted};
use otto_core::model::RetrySafety;

fn bundle() -> Bundle {
    Bundle {
        document: crate::spec::parse(
            "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: t }\nspec:\n  entrypoint: w\n  templates:\n  - name: w\n    tool: { name: bash, arguments: {} }\n",
        )
        .unwrap(),
        refs: Default::default(),
    }
}

fn new_run(id: &str, key: &str, digest: &str) -> NewRun {
    let b = bundle();
    NewRun {
        id: id.into(),
        workspace: "/ws".into(),
        idempotency_key: key.into(),
        request_digest: digest.into(),
        state: engine::init(id, &b, &Default::default(), 0).unwrap(),
        bundle: b,
        now_ms: 0,
    }
}

#[test]
fn submit_is_idempotent_per_key_and_rejects_a_different_request() {
    let store = SqliteStore::open_in_memory().unwrap();
    let first = store.submit(new_run("r1", "k", "d1")).unwrap();
    assert!(matches!(first, Submitted::Created(_)));
    let again = store.submit(new_run("r2", "k", "d1")).unwrap();
    assert!(matches!(&again, Submitted::Existing(run) if run.id == "r1"));
    assert!(matches!(
        store.submit(new_run("r3", "k", "other")),
        Err(Error::Conflict(_))
    ));
    // No key: every submit creates a run.
    store.submit(new_run("r4", "", "d1")).unwrap();
    store.submit(new_run("r5", "", "d1")).unwrap();
    assert_eq!(store.list("/ws", 10).unwrap().len(), 3);
}

#[test]
fn updates_are_conditional_on_the_revision() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.submit(new_run("r1", "", "d")).unwrap();
    let run = store
        .update("r1", Some(1), 5, &mut |run| {
            Ok(engine::stop(&mut run.state))
        })
        .unwrap();
    assert_eq!(run.revision, 2);
    assert!(matches!(
        store.update("r1", Some(1), 6, &mut |_| Ok(true)),
        Err(Error::Conflict(_))
    ));
    // An unchanged state keeps the revision: repeating a stop is a no-op.
    let run = store
        .update("r1", None, 7, &mut |run| Ok(engine::stop(&mut run.state)))
        .unwrap();
    assert_eq!(run.revision, 2);
    // A failing change rolls back.
    let error = store.update("r1", None, 8, &mut |run| {
        run.state.message = "half".into();
        Err(Error::Conflict("no".into()))
    });
    assert!(error.is_err());
    assert_ne!(store.get("r1").unwrap().state.message, "half");
}

#[test]
fn a_lease_excludes_other_owners_until_it_expires() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.submit(new_run("r1", "", "d")).unwrap();
    assert_eq!(store.orphaned("/ws", 0).unwrap(), ["r1"]);
    store.claim("r1", "a", 0, 1000).unwrap();
    assert!(store.orphaned("/ws", 500).unwrap().is_empty());
    assert_eq!(store.claim("r1", "b", 500, 1000), Err(Error::Owned));
    assert_eq!(
        store.claim("r1", "a", 500, 1000),
        Err(Error::Owned),
        "no double drive"
    );
    store.heartbeat("r1", "a", 900, 1000).unwrap();
    assert_eq!(store.claim("r1", "b", 1500, 1000), Err(Error::Owned));
    // The owner died: no heartbeat, the lease runs out.
    assert_eq!(store.orphaned("/ws", 1900).unwrap(), ["r1"]);
    store.claim("r1", "b", 1900, 1000).unwrap();
    // The old owner's late heartbeat must not steal the lease back.
    assert_eq!(store.heartbeat("r1", "a", 2000, 1000), Err(Error::Owned));
    let kinds: Vec<String> = store
        .events("r1", 0, 10)
        .unwrap()
        .into_iter()
        .map(|e| e.detail)
        .collect();
    assert!(kinds.contains(&"taken over from an expired owner".to_string()));
}

#[test]
fn the_attempt_journal_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workflow-runs.db");
    let record = AttemptRecord {
        run_id: "r1".into(),
        attempt: Attempt {
            node: "main".into(),
            attempt: 1,
            idempotency_key: "wf-r1-main-1".into(),
            work: Work::Tool {
                name: "bash".into(),
                arguments: serde_json::json!({}),
            },
            timeout_ms: None,
        },
        safety: RetrySafety::NonIdempotent,
        outcome: None,
        started_at_ms: 0,
    };
    {
        let store = SqliteStore::open(&path).unwrap();
        store.submit(new_run("r1", "", "d")).unwrap();
        store.begin_attempt(&record).unwrap();
        store.begin_attempt(&record).unwrap();
    }
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.open_attempts("r1").unwrap(), vec![record]);
    store
        .finish_attempt(
            "r1",
            "main",
            1,
            &engine::Outcome::Succeeded { result: "x".into() },
        )
        .unwrap();
    assert!(store.open_attempts("r1").unwrap().is_empty());
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

fn details(store: &SqliteStore, run_id: &str) -> Vec<(String, String)> {
    store
        .events(run_id, 0, 100)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.detail))
        .collect()
}

#[test]
fn open_creates_missing_parent_directories() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a").join("b").join("workflow-runs.db");
    let store = SqliteStore::open(&path).unwrap();
    store.submit(new_run("r1", "", "d")).unwrap();
    assert!(path.is_file());
    assert_eq!(store.get("r1").unwrap().id, "r1");
}

#[test]
fn a_phase_event_is_written_only_when_the_phase_changes() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.submit(new_run("r1", "", "d")).unwrap();
    store
        .update("r1", None, 5, &mut |run| {
            run.state.message = "same phase".into();
            Ok(true)
        })
        .unwrap();
    assert_eq!(details(&store, "r1"), [("submitted".into(), String::new())]);
    store
        .update("r1", None, 6, &mut |run| Ok(engine::stop(&mut run.state)))
        .unwrap();
    let phase = store.get("r1").unwrap().state.phase;
    assert_ne!(phase, engine::RunPhase::Running);
    assert_eq!(
        details(&store, "r1"),
        [
            ("submitted".into(), String::new()),
            ("phase".into(), phase.as_str().to_string())
        ]
    );
}

#[test]
fn events_are_stored_with_their_run_time_kind_and_detail() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.submit(new_run("r1", "", "d")).unwrap();
    store
        .event("r1", 42, "gate", "main.approve: Ship it?")
        .unwrap();
    let events = store.events("r1", 0, 10).unwrap();
    assert_eq!(events.len(), 2);
    let last = &events[1];
    assert_eq!(
        (
            last.run_id.as_str(),
            last.at_ms,
            last.kind.as_str(),
            last.detail.as_str()
        ),
        ("r1", 42, "gate", "main.approve: Ship it?")
    );
    assert!(last.id > events[0].id);
}

/// Writes one event with `detail` and returns the stored detail. The write
/// runs on a thread with a bounded wait, so a cut that never ends fails.
fn stored_detail(detail: String) -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let store = SqliteStore::open_in_memory().unwrap();
        store.submit(new_run("r1", "", "d")).unwrap();
        store.event("r1", 1, "note", &detail).unwrap();
        let events = store.events("r1", 0, 10).unwrap();
        let _ = sender.send(events[1].detail.clone());
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the event is written")
}

#[test]
fn an_event_detail_is_cut_to_4096_bytes_at_a_character_boundary() {
    let exact = "a".repeat(MAX_EVENT_BYTES);
    assert_eq!(stored_detail(exact.clone()), exact);
    let short = "short detail".to_string();
    assert_eq!(stored_detail(short.clone()), short);
    assert_eq!(
        stored_detail("a".repeat(MAX_EVENT_BYTES + 900)),
        "a".repeat(MAX_EVENT_BYTES)
    );
    // "é" is two bytes and occupies bytes 4095 and 4096: the cut moves
    // back to byte 4095.
    let straddling = format!("{}é{}", "a".repeat(MAX_EVENT_BYTES - 1), "b".repeat(10));
    assert_eq!(stored_detail(straddling), "a".repeat(MAX_EVENT_BYTES - 1));
}

#[test]
fn finished_outcome_is_none_until_the_attempt_finishes() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.submit(new_run("r1", "", "d")).unwrap();
    let record = AttemptRecord {
        run_id: "r1".into(),
        attempt: Attempt {
            node: "main".into(),
            attempt: 1,
            idempotency_key: "wf-r1-main-1".into(),
            work: Work::Tool {
                name: "bash".into(),
                arguments: serde_json::json!({}),
            },
            timeout_ms: None,
        },
        safety: RetrySafety::NonIdempotent,
        outcome: None,
        started_at_ms: 0,
    };
    store.begin_attempt(&record).unwrap();
    assert_eq!(store.finished_outcome("r1", "main", 1).unwrap(), None);
    let outcome = engine::Outcome::Failed {
        message: "exit 1".into(),
    };
    store.finish_attempt("r1", "main", 1, &outcome).unwrap();
    assert_eq!(
        store.finished_outcome("r1", "main", 1).unwrap(),
        Some(outcome)
    );
    assert_eq!(store.finished_outcome("r1", "main", 2).unwrap(), None);
}
