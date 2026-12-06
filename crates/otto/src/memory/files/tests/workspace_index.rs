use super::*;

#[test]
fn learned_workspace_conventions_are_available_without_a_lexical_hint() {
    let (_dir, store) = open_temp();
    let project = Scope::new(NAMESPACE_WORKSPACE, "example");
    let mut note = sample_record("rule", &project, "build", "Edit the template instead.");
    note.metadata
        .insert(crate::memory::PROJECT_CORRECTION.into(), "1".into());
    store
        .upsert(&UpsertRequest {
            record: note,
            expected_revision: None,
        })
        .unwrap();
    let mut recall = request(vec![user(&store), project], "add field");
    recall.include_baseline = true;
    assert_eq!(ids(&store.retrieve(&recall).unwrap()), ["rule"]);
    recall.include_baseline = false;
    assert!(store.retrieve(&recall).unwrap().matches.is_empty());
}

#[test]
fn workspace_index_rebuilds_on_open_and_ignores_finder_metadata() {
    let (_dir, store) = open_temp();
    let scope = Scope::new(NAMESPACE_WORKSPACE, "first");
    put(&store, "a", &scope, "", "First project");
    put(
        &store,
        "b",
        &Scope::new(NAMESPACE_WORKSPACE, "second"),
        "",
        "Second project",
    );
    let first = store.root().join("workspaces/first/MEMORY.md");
    fs::remove_file(&first).unwrap();
    fs::write(store.root().join("workspaces/.DS_Store"), b"").unwrap();
    let reopened = FileStore::open(store.root(), MemoryOptions::default()).unwrap();
    let text = fs::read_to_string(first).unwrap();
    assert!(text.contains("First project"));
    assert!(!text.contains("Second project"));
    assert!(reopened.get(&record_ref(&scope, "a")).is_ok());
}

#[test]
fn workspace_index_lists_one_line_per_record_and_removes_forgotten_text() {
    let (_dir, store) = open_temp();
    let scope = Scope::new(NAMESPACE_WORKSPACE, "example");
    put(
        &store,
        "note",
        &scope,
        "generation",
        "Edit the template first.",
    );
    put(
        &store,
        "personal",
        &user(&store),
        "unrelated",
        "Private user note",
    );
    let index = store.root().join("workspaces/example/MEMORY.md");
    let content = fs::read_to_string(&index).expect("workspace memory index");
    assert!(content.contains("Edit the template first."));
    assert!(!content.contains("Private user note"));
    assert!(content.contains("\n## style\n\n- Edit the template first. (note)\n"));
    assert!(!content.contains("Source:") && !content.contains("[record]"));
    assert!(
        index
            .parent()
            .unwrap()
            .join("../../records/note.md")
            .is_file()
    );
    assert_eq!(
        fs::metadata(&index).unwrap().permissions().mode() & 0o777,
        0o600
    );
    store
        .forget(&StoreForgetRequest {
            reference: record_ref(&scope, "note"),
            expected_revision: 1,
            forgotten_at: at(3),
        })
        .unwrap();
    assert!(
        !index.exists()
            || !fs::read_to_string(index)
                .unwrap()
                .contains("Edit the template")
    );
}
