use super::*;

fn canonical_tempdir() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    (dir, base)
}

#[test]
fn canonical_workspace_resolves_symbolic_links_of_an_existing_path() {
    let (_dir, base) = canonical_tempdir();
    std::fs::create_dir(base.join("real")).unwrap();
    std::os::unix::fs::symlink("real", base.join("alias")).unwrap();
    assert_eq!(
        canonical_workspace(&base.join("alias")).unwrap(),
        base.join("real").to_string_lossy()
    );
}

#[test]
fn canonical_workspace_cleans_a_missing_path_lexically() {
    let (_dir, base) = canonical_tempdir();
    assert_eq!(
        canonical_workspace(&base.join("missing/./a/../b")).unwrap(),
        format!("{}/missing/b", base.display())
    );
}

#[test]
fn canonical_workspace_reports_errors_other_than_a_missing_path() {
    let (_dir, base) = canonical_tempdir();
    std::fs::write(base.join("plain.txt"), "x").unwrap();
    assert_eq!(
        canonical_workspace(&base.join("plain.txt/child")),
        Err(Error::Other(format!(
            "resolve workspace symlinks: {}",
            io::Error::from_raw_os_error(libc::ENOTDIR)
        )))
    );
}
