//! Interruption repair checks the parent transcript's writer ownership.

use super::*;

#[derive(Debug)]
struct LostOwnership;

impl otto_session::WriterOwnership for LostOwnership {
    fn check(&self) -> Result<(), String> {
        Err("writer lease lost".into())
    }

    fn release(&self) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn repair_fails_when_the_parent_writer_ownership_check_fails() {
    let root = tempfile::tempdir().unwrap();
    let parent = parent(root.path());
    let parent_path = std::path::PathBuf::from(parent.path());
    drop(child(&parent_path, "t1"));
    parent.set_lease_check(Arc::new(LostOwnership));
    let tasks = Tasks::new().with_admission_transcript(Arc::new(parent));
    assert!(tasks.recovery_writer().is_some());
    activate(&parent_path, &tasks, &Inbox::default(), &mut Vec::new());
    let task = tasks.get("t1").expect("the child stays visible");
    assert_eq!(task.status, TaskStatus::Unavailable);
    assert_eq!(
        tasks.recovery_diagnostics(),
        [
            "recovery coverage: complete with diagnostics; 1 recovered task snapshots; no execution restarted",
            "recovery: t1 repair failed; resume unavailable: writer lease lost"
        ]
    );
    let records = interrupted::inventory(&parent_path).records;
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].final_status, None,
        "no interruption is appended without writer ownership"
    );
}
