//! Tests for the `Root` contract: child-directory validation, the step and
//! restart limits of the walker, the symbolic-link limit, flag handling of
//! `open_file`, `mkdir_all` failures and the stat classification helpers.

use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn temp_root() -> (tempfile::TempDir, Root) {
    let directory = tempfile::tempdir().expect("temp dir");
    let root = Root::open(directory.path()).expect("open root");
    (directory, root)
}

/// Builds a relative path from `count` copies of `unit` followed by `tail`.
fn repeated(unit: &str, count: usize, tail: &str) -> PathBuf {
    let mut text = unit.repeat(count);
    text.push_str(tail);
    PathBuf::from(text)
}

const INVALID_CHILD_NAMES: [&str; 4] = ["", ".", "..", "a/b"];

fn assert_invalid_child(result: io::Result<Root>, name: &str) {
    let error = result.expect_err(name);
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{name:?}");
    assert_eq!(error.to_string(), "invalid child directory", "{name:?}");
}

#[test]
fn create_new_child_directory_rejects_names_that_are_not_one_normal_component() {
    let (dir, root) = temp_root();
    std::fs::create_dir(dir.path().join("a")).expect("mkdir a");
    for name in INVALID_CHILD_NAMES {
        assert_invalid_child(root.create_new_child_directory(name, Mode::S_IRWXU), name);
    }
    assert!(!dir.path().join("a/b").exists());
}

#[test]
fn create_new_child_directory_creates_exclusively_and_pins_the_child() {
    let (dir, root) = temp_root();
    let child = root
        .create_new_child_directory("child", Mode::S_IRWXU)
        .expect("create child");
    let metadata = std::fs::symlink_metadata(dir.path().join("child")).expect("lstat");
    assert!(metadata.is_dir());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
    child
        .open_file(
            Path::new("inside.txt"),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )
        .expect("create through the child handle");
    assert!(dir.path().join("child/inside.txt").is_file());

    let error = root
        .create_new_child_directory("child", Mode::S_IRWXU)
        .expect_err("second creation");
    assert_eq!(error.raw_os_error(), Some(libc::EEXIST));
}

#[test]
fn create_child_directory_rejects_names_that_are_not_one_normal_component() {
    let (dir, root) = temp_root();
    std::fs::create_dir(dir.path().join("a")).expect("mkdir a");
    for name in INVALID_CHILD_NAMES {
        assert_invalid_child(root.create_child_directory(name, Mode::S_IRWXU), name);
    }
    assert!(!dir.path().join("a/b").exists());
}

#[test]
fn create_child_directory_creates_or_reuses_a_directory_and_pins_it() {
    let (dir, root) = temp_root();
    let child = root
        .create_child_directory("child", Mode::S_IRWXU)
        .expect("create child");
    let metadata = std::fs::symlink_metadata(dir.path().join("child")).expect("lstat");
    assert!(metadata.is_dir());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
    drop(child);

    std::fs::write(dir.path().join("child/existing.txt"), "kept").expect("write");
    let again = root
        .create_child_directory("child", Mode::S_IRWXU)
        .expect("an existing directory is reused");
    let entries = again.read_dir(Path::new(".")).expect("read_dir");
    assert_eq!(
        entries,
        vec![DirEntry {
            name: OsString::from("existing.txt"),
            is_dir: false,
            is_symlink: false,
            is_regular: true,
        }]
    );
}

#[test]
fn create_child_directory_refuses_an_existing_file_and_a_symlink() {
    let (dir, root) = temp_root();
    std::fs::write(dir.path().join("plain"), "x").expect("write");
    let error = root
        .create_child_directory("plain", Mode::S_IRWXU)
        .expect_err("regular file");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));

    std::fs::create_dir(dir.path().join("real")).expect("mkdir");
    symlink("real", dir.path().join("link")).expect("symlink");
    let error = root
        .create_child_directory("link", Mode::S_IRWXU)
        .expect_err("symlink");
    assert!(
        matches!(
            error.raw_os_error(),
            Some(libc::ELOOP) | Some(libc::ENOTDIR)
        ),
        "{error:?}"
    );
}

#[test]
fn remove_directory_removes_only_an_empty_directory() {
    let (dir, root) = temp_root();
    std::fs::create_dir(dir.path().join("empty")).expect("mkdir");
    std::fs::create_dir(dir.path().join("full")).expect("mkdir");
    std::fs::write(dir.path().join("full/file"), "x").expect("write");
    std::fs::write(dir.path().join("plain"), "x").expect("write");

    root.remove_directory(Path::new("empty"))
        .expect("remove empty");
    assert!(!dir.path().join("empty").exists());

    let error = root
        .remove_directory(Path::new("full"))
        .expect_err("not empty");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTEMPTY));
    assert!(dir.path().join("full/file").exists());

    let error = root
        .remove_directory(Path::new("plain"))
        .expect_err("regular file");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
    assert!(dir.path().join("plain").exists());
}

/// Builds `d/d/.../d` with `depth` levels below the root.
fn deep_tree(base: &Path, depth: usize) {
    let relative = repeated("d/", depth, "");
    std::fs::create_dir_all(base.join(relative)).expect("deep tree");
}

#[test]
fn many_steps_without_restarts_resolve() {
    // 300 components: 300 steps, 0 restarts. Only the step limit is exceeded.
    let (dir, root) = temp_root();
    deep_tree(dir.path(), 300);
    let stat = root.stat(&repeated("d/", 299, "d")).expect("stat");
    assert!(is_dir(&stat));
}

#[test]
fn many_steps_with_exactly_the_restart_limit_resolve() {
    // 8 `a/..` pairs (16 steps, 8 restarts) and 260 components: 276 steps.
    // The restart count equals the limit and does not exceed it.
    let (dir, root) = temp_root();
    std::fs::create_dir(dir.path().join("a")).expect("mkdir a");
    deep_tree(dir.path(), 260);
    let path = repeated("a/../", 8, &repeated("d/", 259, "d").to_string_lossy());
    let stat = root.stat(&path).expect("stat");
    assert!(is_dir(&stat));
}

#[test]
fn exactly_the_step_limit_with_many_restarts_resolves() {
    // 127 `a/..` pairs take 254 steps and 127 restarts; the final `f` is step
    // 255, which equals the step limit and does not exceed it.
    let (dir, root) = temp_root();
    std::fs::create_dir(dir.path().join("a")).expect("mkdir a");
    std::fs::write(dir.path().join("f"), "x").expect("write f");
    let stat = root.stat(&repeated("a/../", 127, "f")).expect("stat");
    assert!(is_regular(&stat));
}

#[test]
fn exceeding_both_the_step_and_restart_limits_fails() {
    // 128 `a/..` pairs: step 256 starts with 127 restarts, so both limits are
    // exceeded and the walk stops with ENAMETOOLONG.
    let (dir, root) = temp_root();
    std::fs::create_dir(dir.path().join("a")).expect("mkdir a");
    std::fs::write(dir.path().join("f"), "x").expect("write f");
    let error = root
        .stat(&repeated("a/../", 128, "f"))
        .expect_err("too long");
    assert_eq!(error.raw_os_error(), Some(libc::ENAMETOOLONG));
}

#[test]
fn consecutive_parent_components_count_as_one_restart() {
    // Each `a/b/../..` group is 3 steps and 1 restart when the two `..` are
    // removed together: 84 groups and `f` are 253 steps. Counting each `..`
    // as its own restart would take 5 steps per group and exceed the limits.
    let (dir, root) = temp_root();
    std::fs::create_dir_all(dir.path().join("a/b")).expect("mkdir a/b");
    std::fs::write(dir.path().join("f"), "x").expect("write f");
    let stat = root.stat(&repeated("a/b/../../", 84, "f")).expect("stat");
    assert!(is_regular(&stat));
}

#[test]
fn trailing_parent_components_resolve_to_the_root() {
    let (dir, root) = temp_root();
    std::fs::create_dir_all(dir.path().join("a/b")).expect("mkdir a/b");
    let root_stat = root.stat(Path::new(".")).expect("stat root");
    for path in ["a/..", "a/b/../..", "a/b/.."] {
        let stat = root.stat(Path::new(path)).expect(path);
        let want = if path == "a/b/.." {
            root.stat(Path::new("a")).expect("stat a")
        } else {
            root_stat
        };
        assert_eq!(
            (stat.st_dev, stat.st_ino),
            (want.st_dev, want.st_ino),
            "{path}"
        );
    }
    let error = root.stat(Path::new("a/../..")).expect_err("escape");
    assert_eq!(error.to_string(), "path escapes from parent");
}

/// Creates `link1 -> link2 -> ... -> link<count> -> target`.
fn symlink_chain(base: &Path, count: usize) {
    std::fs::write(base.join("target"), "end of chain").expect("write target");
    for index in 1..=count {
        let next = if index == count {
            "target".to_owned()
        } else {
            format!("link{}", index + 1)
        };
        symlink(next, base.join(format!("link{index}"))).expect("symlink");
    }
}

#[test]
fn eight_symbolic_links_are_followed_and_nine_are_refused() {
    let (dir, root) = temp_root();
    symlink_chain(dir.path(), 8);
    let mut file = root
        .open_file(Path::new("link1"), OFlag::O_RDONLY, Mode::empty())
        .expect("eight links");
    let mut content = String::new();
    std::io::Read::read_to_string(&mut file, &mut content).expect("read");
    assert_eq!(content, "end of chain");

    symlink("link1", dir.path().join("link0")).expect("symlink");
    let error = root
        .open_file(Path::new("link0"), OFlag::O_RDONLY, Mode::empty())
        .expect_err("nine links");
    assert_eq!(error.raw_os_error(), Some(libc::ELOOP));
}

#[test]
fn exclusive_creation_over_a_symlink_fails_without_creating_its_target() {
    let (dir, root) = temp_root();
    symlink("target", dir.path().join("link")).expect("symlink");
    let error = root
        .open_file(
            Path::new("link"),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )
        .expect_err("link exists");
    assert_eq!(error.raw_os_error(), Some(libc::EEXIST));
    assert!(!dir.path().join("target").exists());
}

#[test]
fn a_caller_no_follow_flag_does_not_let_an_absolute_link_escape() {
    let (dir, root) = temp_root();
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("secret"), "outside").expect("write");
    symlink(outside.path().join("secret"), dir.path().join("link")).expect("symlink");
    let error = root
        .open_file(
            Path::new("link"),
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW,
            Mode::empty(),
        )
        .expect_err("absolute link");
    assert_eq!(error.to_string(), "path escapes from parent");
}

#[test]
fn a_caller_close_on_exec_flag_stays_set() {
    let (dir, root) = temp_root();
    std::fs::write(dir.path().join("file"), "x").expect("write");
    for flags in [OFlag::O_RDONLY, OFlag::O_RDONLY | OFlag::O_CLOEXEC] {
        let file = root
            .open_file(Path::new("file"), flags, Mode::empty())
            .expect("open");
        let fd_flags = nix::fcntl::fcntl(&file, nix::fcntl::FcntlArg::F_GETFD).expect("F_GETFD");
        assert_eq!(fd_flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC, "{flags:?}");
    }
}

#[test]
fn mkdir_all_fails_below_a_regular_file() {
    let (dir, root) = temp_root();
    std::fs::write(dir.path().join("file"), "x").expect("write");
    let error = root
        .mkdir_all(Path::new("file/sub"), Mode::S_IRWXU)
        .expect_err("parent is a file");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
}

#[test]
fn mkdir_all_follows_a_symlink_to_a_directory() {
    let (dir, root) = temp_root();
    std::fs::create_dir(dir.path().join("real")).expect("mkdir");
    symlink("real", dir.path().join("link")).expect("symlink");
    root.mkdir_all(Path::new("link/sub"), Mode::S_IRWXU)
        .expect("mkdir_all");
    assert!(
        std::fs::symlink_metadata(dir.path().join("real/sub"))
            .expect("lstat")
            .is_dir()
    );
}

#[test]
fn read_dir_of_a_regular_file_is_not_a_directory() {
    let (dir, root) = temp_root();
    std::fs::write(dir.path().join("file"), "x").expect("write");
    let error = root.read_dir(Path::new("file")).expect_err("regular file");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
}

#[test]
fn read_dir_of_an_unreadable_regular_file_is_not_a_directory() {
    // `O_DIRECTORY` makes the open fail with ENOTDIR before the permission
    // check; without it the open of a mode-000 file fails with EACCES.
    let (dir, root) = temp_root();
    let file = dir.path().join("locked");
    std::fs::write(&file, "x").expect("write");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let result = root.read_dir(Path::new("locked"));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("restore");
    let error = result.expect_err("regular file");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
}

#[test]
fn read_dir_of_a_fifo_fails_without_blocking() {
    let (dir, root) = temp_root();
    nix::unistd::mkfifo(&dir.path().join("fifo"), Mode::S_IRUSR | Mode::S_IWUSR).expect("mkfifo");
    let error = root.read_dir(Path::new("fifo")).expect_err("fifo");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
}

#[test]
fn stat_helpers_classify_the_file_type_and_return_the_permission_bits() {
    let (dir, root) = temp_root();
    std::fs::write(dir.path().join("file"), "x").expect("write");
    std::fs::set_permissions(
        dir.path().join("file"),
        std::fs::Permissions::from_mode(0o640),
    )
    .expect("chmod");
    std::fs::create_dir(dir.path().join("sub")).expect("mkdir");
    std::fs::set_permissions(
        dir.path().join("sub"),
        std::fs::Permissions::from_mode(0o751),
    )
    .expect("chmod");
    symlink("file", dir.path().join("link")).expect("symlink");

    let file = root.lstat(Path::new("file")).expect("lstat file");
    let sub = root.lstat(Path::new("sub")).expect("lstat sub");
    let link = root.lstat(Path::new("link")).expect("lstat link");

    assert_eq!(mode_bits(&file) & 0o7777, 0o640);
    assert_eq!(mode_bits(&sub) & 0o7777, 0o751);
    assert_eq!(
        (is_dir(&file), is_regular(&file), is_symlink(&file)),
        (false, true, false)
    );
    assert_eq!(
        (is_dir(&sub), is_regular(&sub), is_symlink(&sub)),
        (true, false, false)
    );
    assert_eq!(
        (is_dir(&link), is_regular(&link), is_symlink(&link)),
        (false, false, true)
    );
}
