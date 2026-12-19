//! `Store` through the `SessionHandle` trait object and
//! `PosixSessionRepository` through the `SessionRepository` trait: each call
//! reaches the store or journal operation of the same name.

use super::fork_cases::{FORK_ID, completed_turn};
use super::*;
use crate::lease::LeaseWait;
use crate::recall::Query;
use crate::{PosixSessionRepository, SessionHandle, SessionRepository, lease};
use otto_redact::redactor::Redactor;
use otto_transcript::RuntimeMetadata;

/// A 32-hex session id, as `is_session_id` requires for `custom_data_for`.
const HEX_ID: &str = "0123456789abcdef0123456789abcdef";

fn repository() -> PosixSessionRepository {
    PosixSessionRepository::new(
        Arc::new(PosixDriver),
        lease::Keeper::new(Box::new(|| {}), std::time::Duration::from_secs(1)),
    )
}

fn handle(store: &Store) -> &dyn SessionHandle {
    store
}

/// A store named `<HEX_ID>.jsonl` in the session directory of its workspace.
/// Returns the store, the root and the workspace string.
fn hex_store(temp: &TempDir) -> (Store, PathBuf, String) {
    let workspace = temp.join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let root = temp.join("root");
    let mut header = test_header(&workspace);
    header.id = HEX_ID.into();
    let store = Store::create(&root, header).expect("create store");
    (store, root, workspace.to_string_lossy().into_owned())
}

#[test]
fn the_store_handle_supports_recall_and_answers_from_the_journal() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("handle recall text")).unwrap();
    let handle = handle(&store);
    assert!(handle.supports_recall());
    let hits = handle.recall(Query::Search("recall text"), &Redactor::new(&[]));
    assert!(!hits.limited);
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].text, "handle recall text");
}

#[test]
fn the_store_handle_returns_the_latest_custom_data_of_the_requested_type() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_custom_entry("test.a", r#"{"v":1}"#).unwrap();
    store.append_custom_entry("test.b", r#"{"v":2}"#).unwrap();
    store.append_custom_entry("test.a", r#"{"v":3}"#).unwrap();
    store.append_custom_entry("test.c", r#"{"v":4}"#).unwrap();
    let handle = handle(&store);
    assert_eq!(handle.custom_data("test.a").as_deref(), Some(r#"{"v":3}"#));
    assert_eq!(handle.custom_data("test.b").as_deref(), Some(r#"{"v":2}"#));
    assert_eq!(handle.custom_data("test.missing"), None);
}

#[test]
fn the_store_handle_renames_and_reports_name_and_path() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let handle = handle(&store);
    assert_eq!(handle.path(), store.path());
    assert!(handle.path().ends_with(".jsonl"));
    handle.rename("handle name").unwrap();
    assert_eq!(handle.name(), "handle name");
    assert_eq!(store.name(), "handle name");
    let lines = json_lines(Path::new(&store.path()));
    assert_eq!(lines.last().unwrap()["name"], "handle name");
    assert!(handle.rename("  ").is_err());
}

#[test]
fn the_store_handle_records_thinking_levels_and_runtime() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let handle = handle(&store);
    handle.update_thinking_level("high").unwrap();
    assert_eq!(store.recorded_thinking_level().as_deref(), Some("high"));
    handle.record_thinking_level("low").unwrap();
    assert_eq!(store.recorded_thinking_level().as_deref(), Some("low"));
    assert!(handle.update_thinking_level("bogus").is_err());
    assert!(handle.record_thinking_level("bogus").is_err());

    let runtime = RuntimeMetadata {
        profile: "other".into(),
        provider: "openai-compatible".into(),
        model: "other-model".into(),
    };
    handle.update_runtime(&runtime).unwrap();
    assert_eq!(store.header().model, "other-model");
    assert_eq!(store.header().profile, "other");
}

#[test]
fn closing_the_store_handle_closes_the_store() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("before close")).unwrap();
    handle(&store).close().unwrap();
    assert!(store.append_message(&user("after close")).is_err());
}

#[test]
fn permanent_delete_through_the_store_handle_removes_the_journal() {
    let temp = TempDir::new();
    let (store, root) = new_store(&temp);
    store.append_message(&user("to delete")).unwrap();
    let path = store.path();
    let workspace = store.header().workspace;
    assert!(Path::new(&path).exists());
    handle(&store).permanent_delete(&root, &workspace).unwrap();
    assert!(!Path::new(&path).exists());
}

#[test]
fn the_store_handle_reports_the_store_snapshot() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let usage = otto_core::model::Usage {
        input_tokens: 11,
        output_tokens: 5,
        ..Default::default()
    };
    store
        .append_message(&assistant_with_usage("usage", usage))
        .unwrap();
    let snapshot = handle(&store).snapshot();
    assert_eq!(snapshot, store.snapshot());
    assert!(snapshot.aggregate_usage_present);
    assert_eq!(snapshot.aggregate_usage.input_tokens, 11);
}

#[test]
fn the_store_handle_reports_the_lease_and_recovery_of_a_takeover() {
    let (_temp, store, _path) = take_over_with(&[("call-1", "write")], &[], read_only_tools);
    let handle = handle(&store);
    assert!(handle.lease().is_some());
    let recovery = handle.take_recovery().expect("takeover recorded");
    assert_eq!(recovery.repaired.len(), 1);
    assert!(handle.take_recovery().is_none());
    store.close().unwrap();
}

#[test]
fn the_store_handle_reports_where_a_fork_came_from() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    completed_turn(&store, "t1", "first");
    let source = store.path();
    let forked = repository().fork(&source, None, FORK_ID, None).unwrap();
    let (fork, _) = Store::open(&forked.path).unwrap();
    let origin = handle(&fork).forked_from().expect("fork record");
    assert_eq!(origin.source_session_id, store.header().id);
    assert!(handle(&store).forked_from().is_none());
}

#[test]
fn the_repository_reports_the_wait_for_a_lease_another_host_holds() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let path = store.path();
    store.close().unwrap();
    assert_eq!(repository().lease_wait(&path), None);
    write_lease_dir_by_hand(Path::new(&path), 6, 1, "stopped-host", 9001, false);
    assert_eq!(
        repository().lease_wait(&path),
        Some(LeaseWait {
            seconds: 7,
            host: "stopped-host".into(),
            pid: 9001,
        })
    );
}

#[test]
fn the_repository_reads_custom_data_by_reference_and_by_session_id() {
    let temp = TempDir::new();
    let (store, root, workspace) = hex_store(&temp);
    store.append_custom_entry("test.a", r#"{"v":1}"#).unwrap();
    store.append_custom_entry("test.b", r#"{"v":2}"#).unwrap();
    store.append_custom_entry("test.a", r#"{"v":3}"#).unwrap();
    let path = store.path();
    assert!(path.ends_with(&format!("{HEX_ID}.jsonl")), "{path}");
    let repository = repository();
    assert_eq!(
        repository.custom_data(&path, "test.a").as_deref(),
        Some(r#"{"v":3}"#)
    );
    assert_eq!(
        repository.custom_data(&path, "test.b").as_deref(),
        Some(r#"{"v":2}"#)
    );
    assert_eq!(repository.custom_data(&path, "test.missing"), None);
    assert_eq!(
        repository
            .custom_data_for(&root, &workspace, HEX_ID, "test.a")
            .as_deref(),
        Some(r#"{"v":3}"#)
    );
    // Not 32 lowercase hexadecimal characters: never turned into a path.
    let upper = HEX_ID.to_uppercase();
    assert_eq!(
        repository.custom_data_for(&root, &workspace, &upper, "test.a"),
        None
    );
}

#[test]
fn custom_data_for_refuses_a_file_whose_header_names_another_session() {
    let temp = TempDir::new();
    let (store, root, workspace) = hex_store(&temp);
    store.append_custom_entry("test.a", r#"{"v":1}"#).unwrap();
    let path = PathBuf::from(store.path());
    store.close().unwrap();
    let other = "fedcba9876543210fedcba9876543210";
    fs::copy(&path, path.with_file_name(format!("{other}.jsonl"))).unwrap();
    let repository = repository();
    assert_eq!(
        repository.custom_data_for(&root, &workspace, other, "test.a"),
        None
    );
    assert_eq!(
        repository
            .custom_data_for(&root, &workspace, HEX_ID, "test.a")
            .as_deref(),
        Some(r#"{"v":1}"#)
    );
}

#[test]
fn the_repository_lists_fork_points_and_the_context_before_a_turn() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let first = completed_turn(&store, "t1", "first");
    let kept = store.messages();
    let second = completed_turn(&store, "t2", "second");
    let path = store.path();
    let repository = repository();
    let points = repository.fork_points(&path).unwrap();
    let summary: Vec<_> = points
        .iter()
        .map(|point| (point.entry_id.as_str(), point.prompt.as_str()))
        .collect();
    assert_eq!(
        summary,
        [(first.as_str(), "first"), (second.as_str(), "second")]
    );
    assert_eq!(repository.fork_context(&path, "second").unwrap(), kept);
    assert_eq!(kept.len(), 2);
}

#[test]
fn the_repository_lists_sessions_and_prepares_one_with_its_info() {
    let temp = TempDir::new();
    let (store, root, workspace) = hex_store(&temp);
    store.append_message(&user("listed")).unwrap();
    let path = store.path();
    store.close().unwrap();
    let repository = repository();
    let listed = repository.list(&root, &workspace, "", 10).unwrap();
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].id, HEX_ID);
    assert_eq!(listed.sessions[0].path, path);
    let prepared = repository.prepare(&path, None).unwrap();
    let info = prepared.info();
    assert_eq!(info.id, HEX_ID);
    assert_eq!(info.path, path);
    prepared.close().unwrap();
}
