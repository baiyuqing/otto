//! Resolution cases of `Workspace` that the tests in `confined.rs` do not
//! cover: absolute symbolic links that point back into the root, symbolic
//! links below a missing directory, a regular file used as a directory, the
//! root-relative output of `write_target` and `existing_relative`, and
//! non-blocking opens of a FIFO.

use super::*;
use std::sync::mpsc;
use std::time::Duration;

fn open_workspace(root: &Path) -> Workspace {
    Workspace::new(root).expect("workspace should open")
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).expect("path should canonicalize")
}

fn assert_not_a_directory(result: io::Result<impl std::fmt::Debug>, case: &str) {
    let error = result.expect_err(case);
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR), "{case}: {error}");
}

#[test]
fn write_target_is_the_root_relative_name_of_the_written_file() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let canonical_root = canonical(root.path());
    std::fs::create_dir(root.path().join("inside")).unwrap();
    std::os::unix::fs::symlink("inside", root.path().join("inside_link")).unwrap();
    let workspace = open_workspace(root.path());

    for (path, want) in [
        (PathBuf::from("inside_link/new.txt"), "inside/new.txt"),
        (PathBuf::from("a/./b//c.txt"), "a/b/c.txt"),
        (canonical_root.join("nested/file.txt"), "nested/file.txt"),
        (PathBuf::from(""), "."),
        (root.path().to_path_buf(), "."),
    ] {
        assert_eq!(
            workspace.write_target(&path).unwrap(),
            want,
            "write_target({})",
            path.display()
        );
    }

    let error = workspace
        .write_target(&outside.path().join("file.txt"))
        .expect_err("a path outside the workspace has no write target");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(
        error.to_string().starts_with("path escapes workspace: "),
        "{error}"
    );
}

#[test]
fn existing_relative_replaces_symbolic_links_with_their_targets() {
    let root = tempfile::tempdir().unwrap();
    let canonical_root = canonical(root.path());
    std::fs::create_dir(root.path().join("inside")).unwrap();
    std::fs::write(root.path().join("inside/file.txt"), "ok").unwrap();
    std::os::unix::fs::symlink("inside", root.path().join("link")).unwrap();
    std::os::unix::fs::symlink("inside/file.txt", root.path().join("file-link")).unwrap();
    let workspace = open_workspace(root.path());

    for path in [
        PathBuf::from("inside/file.txt"),
        PathBuf::from("./inside//file.txt"),
        PathBuf::from("link/file.txt"),
        PathBuf::from("file-link"),
        canonical_root.join("inside/file.txt"),
        canonical_root.join("link/file.txt"),
    ] {
        assert_eq!(
            workspace.existing_relative(&path).unwrap(),
            PathBuf::from("inside/file.txt"),
            "existing_relative({})",
            path.display()
        );
    }
}

#[test]
fn absolute_symbolic_links_into_the_workspace_resolve_to_their_targets() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("target.txt"), "content").unwrap();
    std::fs::create_dir(root.path().join("inside")).unwrap();
    // The root handle refuses absolute link targets; the workspace verifies
    // that these stay inside and converts them to root-relative names.
    std::os::unix::fs::symlink(root.path().join("target.txt"), root.path().join("abs-link"))
        .unwrap();
    std::os::unix::fs::symlink(root.path().join("inside"), root.path().join("abs-inside")).unwrap();
    let workspace = open_workspace(root.path());

    assert_eq!(
        workspace.existing_relative(Path::new("abs-link")).unwrap(),
        PathBuf::from("target.txt")
    );
    let mut content = String::new();
    std::io::Read::read_to_string(
        &mut workspace.open(Path::new("abs-link")).unwrap(),
        &mut content,
    )
    .unwrap();
    assert_eq!(content, "content");

    assert_eq!(
        workspace
            .write_relative(Path::new("abs-inside/new.txt"))
            .unwrap(),
        PathBuf::from("inside/new.txt")
    );
    assert_eq!(
        workspace
            .write_target(Path::new("abs-inside/new.txt"))
            .unwrap(),
        "inside/new.txt"
    );
}

#[test]
fn write_relative_keeps_an_intermediate_symbolic_link_below_a_missing_directory() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("real")).unwrap();
    std::os::unix::fs::symlink("real", root.path().join("alias")).unwrap();
    let workspace = open_workspace(root.path());

    // The relative form keeps intermediate symbolic links; only the
    // final element is resolved.
    assert_eq!(
        workspace
            .write_relative(Path::new("alias/missing/new.txt"))
            .unwrap(),
        PathBuf::from("alias/missing/new.txt")
    );
    assert_eq!(
        workspace
            .write_relative(Path::new("missing/dir/new.txt"))
            .unwrap(),
        PathBuf::from("missing/dir/new.txt")
    );
}

#[test]
fn the_empty_path_and_dot_name_the_root_for_writes() {
    let root = tempfile::tempdir().unwrap();
    let workspace = open_workspace(root.path());
    for path in ["", "."] {
        assert_eq!(
            workspace.write_relative(Path::new(path)).unwrap(),
            PathBuf::from("."),
            "write_relative({path:?})"
        );
        assert_eq!(
            workspace.existing_relative(Path::new(path)).unwrap(),
            PathBuf::from("."),
            "existing_relative({path:?})"
        );
    }
}

#[test]
fn a_regular_file_used_as_a_directory_is_not_a_directory() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("plain.txt"), "x").unwrap();
    let workspace = open_workspace(root.path());
    let path = Path::new("plain.txt/child");

    assert_not_a_directory(workspace.write_relative(path), "write_relative");
    assert_not_a_directory(workspace.resolve_for_write(path), "resolve_for_write");
    assert_not_a_directory(workspace.write_target(path), "write_target");
}

#[test]
fn mutation_key_uses_the_parent_directory_identity_only_for_a_directory() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("plain.txt"), "x").unwrap();
    let workspace = open_workspace(root.path());
    let root_metadata = std::fs::metadata(workspace.root()).unwrap();

    assert_eq!(
        workspace.mutation_key(Path::new("plain.txt")),
        MutationKey::Entry {
            device: std::os::unix::fs::MetadataExt::dev(&root_metadata),
            inode: std::os::unix::fs::MetadataExt::ino(&root_metadata),
            name: b"plain.txt".to_vec(),
        }
    );
    // A regular file is not a parent directory, so the key falls back to the
    // cleaned spelling.
    assert_eq!(
        workspace.mutation_key(Path::new("./plain.txt//child")),
        MutationKey::Path(b"plain.txt/child".to_vec())
    );
}

#[test]
fn opening_a_fifo_does_not_wait_for_a_writer() {
    let root = tempfile::tempdir().unwrap();
    let fifo = root.path().join("pipe");
    nix::unistd::mkfifo(&fifo, Mode::from_bits_truncate(0o600)).unwrap();
    let workspace = open_workspace(root.path());

    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = workspace.open(Path::new("pipe"));
        let _ = sender.send(result.map(|file| file.metadata().map(|m| m.file_type())));
    });
    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok(result) => {
            let file_type = result.unwrap().unwrap();
            assert!(
                std::os::unix::fs::FileTypeExt::is_fifo(&file_type),
                "{file_type:?}"
            );
        }
        Err(_) => {
            // Release the blocked reader before failing: a non-blocking open
            // for writing succeeds once a reader is waiting.
            let _ = nix::fcntl::open(&fifo, OFlag::O_WRONLY | OFlag::O_NONBLOCK, Mode::empty());
            panic!("Workspace::open blocked on a FIFO for 10 s");
        }
    }
}
