use super::*;

#[test]
fn workspace_key_is_the_session_key_of_an_existing_marker() {
    let dir = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(dir.path()).unwrap();
    let marked = identity::initialize(&canonical, "").unwrap();
    assert_eq!(workspace_key(dir.path()).unwrap(), marked.session_key);
}

#[test]
fn workspace_key_creates_a_marker_and_returns_its_session_key() {
    let parent = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(parent.path()).unwrap();
    let workspace = canonical.join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::os::unix::fs::symlink("workspace", canonical.join("alias")).unwrap();

    let key = workspace_key(&canonical.join("alias")).unwrap();
    let marked = identity::read(&workspace)
        .unwrap()
        .expect("workspace_key writes the marker of the resolved directory");
    assert_eq!(key, marked.session_key);
    assert!(!key.is_empty());
    assert_eq!(workspace_key(&workspace).unwrap(), key);
}
