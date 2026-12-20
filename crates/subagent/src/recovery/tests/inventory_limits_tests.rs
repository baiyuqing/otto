//! Inventory ordering, identity checks, lifecycle-fact validation and the
//! documented byte limits: 16 MiB per child, 64 MiB per scan.

use super::*;

const MIB: u64 = 1024 * 1024;
const PADDING: &str = "padding-0123456789-padding";

fn diagnostic(path: &Path, error: &str) -> String {
    format!("recovery: {}: {error}", path.display())
}

#[test]
fn inventory_orders_records_by_the_numeric_task_counter() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    for id in ["t2", "t10", "t9", "t1"] {
        drop(child(&path, id));
    }
    // File names sort as t1-, t10-, t2-, t9-; the counter order differs.
    let inventory = interrupted::inventory(&path);
    assert!(inventory.complete, "{:?}", inventory.diagnostics);
    let ids: Vec<_> = inventory
        .records
        .iter()
        .map(|record| record.task_id.as_str())
        .collect();
    assert_eq!(ids, ["t1", "t2", "t9", "t10"]);
    assert_eq!(inventory.highest_counter, 10);
}

#[test]
fn debug_output_of_a_record_names_the_evidence_without_its_bytes() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    drop(child(&path, "t1"));
    let record = interrupted::inventory(&path).records.remove(0);
    let debug = format!("{record:?}");
    assert!(debug.contains("evidence: Some(Evidence { .. })"), "{debug}");
    assert!(!debug.contains("openai-compatible"), "{debug}");
}

#[test]
fn a_children_path_that_is_not_a_directory_is_incomplete_not_missing() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    std::fs::write(path.with_extension(""), "not a directory").unwrap();
    let inventory = interrupted::inventory(&path);
    assert!(!inventory.complete);
    assert!(!inventory.directory_missing);
    assert!(inventory.records.is_empty());
    assert_eq!(
        inventory.diagnostics.len(),
        1,
        "{:?}",
        inventory.diagnostics
    );
    assert!(
        inventory.diagnostics[0].starts_with(&format!(
            "recovery: cannot scan {}: ",
            path.with_extension("").display()
        )),
        "{:?}",
        inventory.diagnostics
    );
}

#[test]
fn an_attempt_fact_with_another_version_or_an_empty_attempt_id_is_rejected() {
    for attempt in [
        r#"{"version":2,"taskId":"t1","attemptId":"attempt-x","lineage":"resumed"}"#,
        r#"{"version":1,"taskId":"t1","attemptId":"","lineage":"resumed"}"#,
    ] {
        let root = tempfile::tempdir().unwrap();
        let parent = parent(root.path());
        let path = std::path::PathBuf::from(parent.path());
        let store = child(&path, "t1");
        store
            .append_custom_entry("otto.task_attempt", attempt)
            .unwrap();
        let child_path = std::path::PathBuf::from(store.path());
        drop(store);
        let inventory = interrupted::inventory(&path);
        assert!(!inventory.complete, "{attempt}");
        assert!(inventory.records.is_empty(), "{attempt}");
        assert_eq!(
            inventory.diagnostics,
            [diagnostic(
                &child_path,
                "unsupported or malformed attempt fact"
            )],
            "{attempt}"
        );
    }
}

#[test]
fn a_file_name_that_does_not_name_the_task_and_child_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    let store = child(&path, "t1");
    let original = std::path::PathBuf::from(store.path());
    drop(store);
    let renamed = path.with_extension("").join("t1-other.jsonl");
    std::fs::rename(&original, &renamed).unwrap();
    let inventory = interrupted::inventory(&path);
    assert!(!inventory.complete);
    assert!(inventory.records.is_empty());
    assert_eq!(
        inventory.diagnostics,
        [diagnostic(
            &renamed,
            "task/header/filename identity mismatch"
        )]
    );
}

#[test]
fn a_task_id_without_a_numeric_counter_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    let store = child(&path, "job1");
    let child_path = std::path::PathBuf::from(store.path());
    drop(store);
    let inventory = interrupted::inventory(&path);
    assert!(!inventory.complete);
    assert!(inventory.records.is_empty());
    assert_eq!(
        inventory.diagnostics,
        [diagnostic(
            &child_path,
            "task/header/filename identity mismatch"
        )]
    );
}

#[test]
fn write_admission_rejects_a_new_file_with_the_same_bytes() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    let store = child(&path, "t1");
    let child_path = std::path::PathBuf::from(store.path());
    drop(store);
    let record = interrupted::inventory(&path).records.remove(0);
    let original = std::fs::read(&child_path).unwrap();
    // Write the copy while the original still exists so it gets another inode.
    let copy = child_path.with_extension("copy");
    std::fs::write(&copy, &original).unwrap();
    std::fs::rename(&copy, &child_path).unwrap();

    let error = interrupted::open_validated(&record, None).unwrap_err();
    assert!(
        error.contains("recovery transcript changed before write admission"),
        "{error}"
    );
    assert!(interrupted::mark_interrupted_with_writer(&record, None, None).is_err());
    assert_eq!(std::fs::read(&child_path).unwrap(), original);
}

/// A valid unfinished child `id` whose file is exactly `total` bytes: an
/// unrelated custom entry carries padding that is widened to fit.
fn sized_child(parent: &Path, id: &str, total: u64) -> std::path::PathBuf {
    let store = child(parent, id);
    store
        .append_custom_entry(
            "otto.local_command",
            &serde_json::json!({ "command": PADDING }).to_string(),
        )
        .unwrap();
    let path = std::path::PathBuf::from(store.path());
    drop(store);
    let text = std::fs::read_to_string(&path).unwrap();
    let extra = usize::try_from(total).unwrap() - text.len();
    let widened = text.replacen(PADDING, &format!("{PADDING}{}", "x".repeat(extra)), 1);
    std::fs::write(&path, widened).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), total);
    path
}

#[test]
fn a_child_of_exactly_16_mib_is_scanned_and_repairable() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    let child_path = sized_child(&path, "t1", 16 * MIB);
    let inventory = interrupted::inventory(&path);
    assert!(inventory.complete, "{:?}", inventory.diagnostics);
    assert!(inventory.diagnostics.is_empty());
    assert_eq!(inventory.records.len(), 1);
    assert_eq!(inventory.records[0].task_id, "t1");
    assert_eq!(inventory.records[0].final_status, None);

    interrupted::mark_interrupted_with_writer(&inventory.records[0], None, None)
        .expect("the validated 16 MiB child accepts the interruption");
    let (entries, _) = Store::read_entries(&child_path).unwrap();
    let custom = entries
        .last()
        .and_then(|entry| entry.custom.as_ref())
        .unwrap();
    assert_eq!(custom.custom_type, "otto.task_result");
    let data: serde_json::Value =
        serde_json::from_str(custom.data.as_ref().unwrap().get()).unwrap();
    assert_eq!(
        data,
        serde_json::json!({"status": "interrupted", "error": ""})
    );
}

#[test]
fn the_scan_admits_exactly_64_mib_and_stops_after_the_child_that_exceeds_it() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let path = std::path::PathBuf::from(parent.path());
    for id in ["t1", "t2", "t3", "t4"] {
        sized_child(&path, id, 16 * MIB);
    }
    let over = std::path::PathBuf::from(child(&path, "t5").path());
    drop(child(&path, "t6"));

    let inventory = interrupted::inventory(&path);
    let ids: Vec<_> = inventory
        .records
        .iter()
        .map(|record| record.task_id.as_str())
        .collect();
    assert_eq!(ids, ["t1", "t2", "t3", "t4"]);
    assert!(!inventory.complete);
    // t6 is never examined: the scan stops once the aggregate is exceeded.
    assert_eq!(
        inventory.diagnostics,
        [diagnostic(&over, "aggregate scan byte limit exceeded")]
    );
    assert_eq!(inventory.highest_counter, 5);
}
