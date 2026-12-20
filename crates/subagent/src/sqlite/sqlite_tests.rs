//! Text truncation at the 64 KiB cap, parent directory creation, and the
//! `TaskReader` trait methods of the SQLite store.

use super::*;

fn context() -> TaskContext {
    TaskContext {
        parent_session: "parent".into(),
        workspace: "<workspace>".into(),
        ..TaskContext::default()
    }
}

fn finished_task(id: &str, prompt: &str) -> Task {
    Task {
        id: id.into(),
        prompt: prompt.into(),
        status: crate::tasks::TaskStatus::Succeeded,
        result: "done".into(),
        ..Task::default()
    }
}

#[test]
fn ascii_text_over_the_cap_keeps_exactly_the_cap() {
    let text = "a".repeat(MAX_TEXT_BYTES + 100);

    assert_eq!(truncate(&text), "a".repeat(MAX_TEXT_BYTES));
    assert_eq!(
        truncate(&"b".repeat(MAX_TEXT_BYTES)),
        "b".repeat(MAX_TEXT_BYTES)
    );
}

/// When the cap falls inside a multi-byte character, the cut moves back to
/// the start of that character, never forward past the cap.
#[test]
fn a_cap_inside_a_character_cuts_before_that_character() {
    // 'a' then two-byte 'é' characters: every 'é' starts at an odd offset,
    // so the even cap falls inside one.
    let text = format!("a{}", "é".repeat(MAX_TEXT_BYTES / 2 + 10));
    let expected = format!("a{}", "é".repeat((MAX_TEXT_BYTES - 2) / 2));
    assert_eq!(expected.len(), MAX_TEXT_BYTES - 1);

    assert_eq!(truncate(&text), expected);
}

#[test]
fn a_truncated_prompt_is_stored_cut_before_the_split_character() {
    let store = Store::open_in_memory().expect("store");
    let prompt = format!("a{}", "é".repeat(MAX_TEXT_BYTES / 2 + 10));
    store.upsert(&context(), &finished_task("t1", &prompt));

    let row = store.get("parent", "t1").expect("get").expect("row exists");

    assert_eq!(
        row.prompt,
        format!("a{}", "é".repeat((MAX_TEXT_BYTES - 2) / 2))
    );
}

/// Opening a database below a directory that does not exist creates the
/// directory with owner-only permissions.
#[test]
fn open_creates_a_missing_parent_directory_with_mode_0700() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let parent = temp.path().join("nested").join("otto");
    let path = parent.join("tasks.db");

    let store = Store::open(&path).expect("the store opens");

    let mode = std::fs::metadata(&parent)
        .expect("the parent exists")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    let file_mode = std::fs::metadata(&path)
        .expect("the database exists")
        .permissions()
        .mode();
    assert_eq!(file_mode & 0o777, 0o600);
    assert!(!store.is_disabled());
}

/// An existing parent directory with wider permissions is narrowed to owner
/// only. The SQLite driver creates a missing parent with mode 0700 by itself,
/// so only an existing directory shows the store's own permission step.
#[test]
fn open_narrows_an_existing_parent_directory_to_mode_0700() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let parent = temp.path().join("shared");
    std::fs::create_dir(&parent).expect("the parent is creatable");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755))
        .expect("the mode is settable");
    let path = parent.join("tasks.db");

    let store = Store::open(&path).expect("the store opens");

    let mode = std::fs::metadata(&parent)
        .expect("the parent exists")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    let file_mode = std::fs::metadata(&path)
        .expect("the database exists")
        .permissions()
        .mode();
    assert_eq!(file_mode & 0o777, 0o600);
    assert!(!store.is_disabled());
}

/// The `TaskReader` trait methods return what the store holds, through a
/// trait object as the HTTP API uses them.
#[test]
fn the_task_reader_trait_lists_and_gets_stored_rows() {
    let store = Store::open_in_memory().expect("store");
    store.upsert(&context(), &finished_task("t1", "first prompt"));
    let reader: &dyn TaskReader = &store;

    let listed = reader.list(&ListQuery::default()).expect("list");
    let row = reader
        .get("parent", "t1")
        .expect("get")
        .expect("row exists");
    let missing = reader.get("parent", "t2").expect("get");

    assert_eq!(listed.tasks.len(), 1);
    assert_eq!(listed.next_before, "");
    for found in [&listed.tasks[0], &row] {
        assert_eq!(found.parent_session, "parent");
        assert_eq!(found.task_id, "t1");
        assert_eq!(found.workspace, "<workspace>");
        assert_eq!(found.prompt, "first prompt");
        assert_eq!(found.status, "succeeded");
        assert_eq!(found.result, "done");
    }
    assert!(missing.is_none());
}
