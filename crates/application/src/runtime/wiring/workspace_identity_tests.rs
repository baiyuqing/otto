use super::*;

#[test]
fn workspace_scope_survives_a_move_and_is_separate_after_fork() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("workspace");
    std::fs::create_dir(&original).unwrap();
    let original = std::fs::canonicalize(original).unwrap();
    let config = MemoryRuntime::default();
    let scope = workspace_memory_scope(&config, original.to_str().unwrap()).unwrap();
    otto_workspace::identity::initialize(&original, "").unwrap();
    let moved = dir.path().join("moved");
    std::fs::rename(&original, &moved).unwrap();
    otto_workspace::identity::initialize(&moved, "").unwrap();
    let moved_scope = workspace_memory_scope(&config, moved.to_str().unwrap()).unwrap();
    assert_eq!(moved_scope, scope);
    crate::runtime::builder::validate_session_workspace(
        original.to_str().unwrap(),
        moved.to_str().unwrap(),
    )
    .unwrap();
    otto_workspace::identity::fork(&moved).unwrap();
    let fork_scope = workspace_memory_scope(&config, moved.to_str().unwrap()).unwrap();
    assert_ne!(fork_scope, scope);
    assert!(
        crate::runtime::builder::validate_session_workspace(
            original.to_str().unwrap(),
            moved.to_str().unwrap()
        )
        .is_err()
    );
}
