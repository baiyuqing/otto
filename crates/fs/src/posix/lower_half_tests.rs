//! Tests for the descriptor, open, lock, mkdir, stat, rename, sync, unlink and
//! tree-removal primitives in the first half of `posix.rs`.

use super::*;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// Environment variable that tells the re-executed test binary to run the
/// descriptor-zero scenario.
const FD_ZERO_CHILD: &str = "OTTO_FS_POSIX_FD_ZERO_CHILD";

/// `(st_dev, st_ino)` of an open descriptor, or the `fstat` error.
fn fd_identity(fd: RawFd) -> io::Result<(u64, u64)> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: stat points at writable storage of exactly one libc::stat.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat succeeded and initialized the structure.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    Ok((stat.st_dev as u64, stat.st_ino as u64))
}

fn path_identity(path: &Path) -> (u64, u64) {
    file_identity(&std::fs::symlink_metadata(path).expect("metadata"))
}

fn close_on_exec(fd: RawFd) -> bool {
    // SAFETY: F_GETFD only reads the descriptor flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert!(flags >= 0, "{}", io::Error::last_os_error());
    flags & libc::FD_CLOEXEC != 0
}

/// A temporary root containing the regular file `file` ("content"), the
/// directory `sub`, a symlink `file-link` to `file` and a symlink `sub-link`
/// to `sub`.
fn fixture() -> (tempfile::TempDir, Dir) {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("file"), b"content").expect("file");
    std::fs::create_dir(home.path().join("sub")).expect("sub");
    std::os::unix::fs::symlink("file", home.path().join("file-link")).expect("file link");
    std::os::unix::fs::symlink("sub", home.path().join("sub-link")).expect("sub link");
    let dir = open_dir_no_follow(home.path()).expect("root");
    (home, dir)
}

/// A `Dir` whose descriptor is not open, so every syscall on it fails with
/// `EBADF`. Dropping it calls `close(-1)`, which also fails and is ignored.
fn closed_dir() -> Dir {
    Dir(-1)
}

#[test]
fn dropping_a_dir_closes_its_descriptor() {
    let home = tempfile::tempdir().expect("home");
    let expected = path_identity(home.path());
    let dir = open_dir_no_follow(home.path()).expect("open");
    let fd = dir.fd();
    assert_eq!(fd_identity(fd).expect("open descriptor"), expected);
    drop(dir);
    // Another test thread may reuse the number, but never for this private
    // temporary directory.
    match fd_identity(fd) {
        Err(error) => assert_eq!(error.raw_os_error(), Some(libc::EBADF), "{error}"),
        Ok(identity) => assert_ne!(identity, expected, "descriptor {fd} stayed open"),
    }
}

/// `open_result` treats only a negative return as failure, so descriptor 0
/// is a valid result. The scenario closes standard input, which is process
/// wide, so it runs in a re-executed copy of this test binary.
#[test]
fn descriptor_zero_is_a_successful_open() {
    if std::env::var_os(FD_ZERO_CHILD).is_some() {
        let home = tempfile::tempdir().expect("home");
        // SAFETY: this process runs only this test; nothing else uses stdin.
        assert_eq!(unsafe { libc::close(0) }, 0);
        let dir = open_dir_no_follow(home.path()).expect("open on descriptor 0");
        assert_eq!(dir.fd(), 0);
        assert_eq!(fd_identity(0).expect("fstat"), path_identity(home.path()));
        return;
    }
    let module = module_path!();
    let test = format!(
        "{}::descriptor_zero_is_a_successful_open",
        module.split_once("::").expect("crate prefix").1
    );
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", &test, "--test-threads=1", "--nocapture"])
        .env(FD_ZERO_CHILD, "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run child");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("test result: ok. 1 passed"), "{stdout}");
}

#[test]
fn open_no_follow_adds_close_on_exec_and_no_follow_to_the_flags() {
    let (home, _dir) = fixture();
    let mut file = open_no_follow(&home.path().join("file"), libc::O_RDWR).expect("open");
    assert!(close_on_exec(file.as_raw_fd()));
    file.write_all(b"C").expect("write through O_RDWR");
    let mut text = String::new();
    std::fs::File::open(home.path().join("file"))
        .expect("reopen")
        .read_to_string(&mut text)
        .expect("read");
    assert_eq!(text, "Content");
    // A caller that already passes O_CLOEXEC still gets it.
    let file = open_no_follow(&home.path().join("file"), libc::O_RDONLY | libc::O_CLOEXEC)
        .expect("open with O_CLOEXEC");
    assert!(close_on_exec(file.as_raw_fd()));
    let error =
        open_no_follow(&home.path().join("file-link"), libc::O_RDONLY).expect_err("symlink");
    assert_eq!(error.raw_os_error(), Some(libc::ELOOP), "{error}");
}

#[test]
fn try_lock_exclusive_takes_the_lock_and_refuses_a_second_description() {
    let home = tempfile::tempdir().expect("home");
    let path = home.path().join("lock");
    std::fs::write(&path, b"").expect("lock file");
    let holder = std::fs::File::open(&path).expect("holder");
    try_lock_exclusive(&holder).expect("uncontended lock");
    let other = std::fs::File::open(&path).expect("other");
    let error = try_lock_exclusive(&other).expect_err("contended lock");
    assert_eq!(error.raw_os_error(), Some(libc::EWOULDBLOCK), "{error}");
    // The lock taken through `try_lock_exclusive` is exclusive: a shared lock
    // through another description is refused too.
    // SAFETY: other stays open through the call.
    let shared = unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    assert_eq!(shared, -1);
    drop(holder);
}

#[test]
fn lock_exclusive_retries_for_the_spawn_grace_then_reports_the_holder() {
    let home = tempfile::tempdir().expect("home");
    let path = home.path().join("lock");
    std::fs::write(&path, b"").expect("lock file");
    let holder = std::fs::File::open(&path).expect("holder");
    lock_exclusive(&holder).expect("uncontended lock");
    let other = std::fs::File::open(&path).expect("other");
    let started = Instant::now();
    let error = lock_exclusive(&other).expect_err("contended lock");
    let elapsed = started.elapsed();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(error.raw_os_error(), None, "{error}");
    assert_eq!(
        error.to_string(),
        "file is already locked by another process"
    );
    assert!(
        elapsed >= SESSION_LOCK_SPAWN_GRACE,
        "returned after {elapsed:?}, before the {SESSION_LOCK_SPAWN_GRACE:?} grace"
    );
    assert!(elapsed < SESSION_LOCK_SPAWN_GRACE + Duration::from_secs(30));
    drop(holder);
}

#[test]
fn lock_exclusive_returns_a_non_contention_error_at_once() {
    // flock on a pipe fails with an errno other than EWOULDBLOCK, which is
    // returned without waiting for the grace period.
    let mut fds = [0; 2];
    // SAFETY: fds has room for the two descriptors pipe writes.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // SAFETY: both descriptors are fresh and owned here.
    let (read_end, _write_end) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
    let started = Instant::now();
    let error = lock_exclusive(&read_end).expect_err("pipe lock");
    assert_ne!(error.kind(), io::ErrorKind::WouldBlock, "{error}");
    assert!(error.raw_os_error().is_some(), "{error}");
    assert!(started.elapsed() < SESSION_LOCK_SPAWN_GRACE);
}

#[test]
fn open_at_no_follow_accepts_dot_only_for_directories() {
    let (home, dir) = fixture();
    let this = open_at_no_follow(&dir, ".", libc::O_RDONLY | libc::O_DIRECTORY).expect("dot");
    assert_eq!(
        fd_identity(this.as_raw_fd()).unwrap(),
        path_identity(home.path())
    );
    let sub = open_at_no_follow(&dir, "sub", libc::O_RDONLY | libc::O_DIRECTORY).expect("sub");
    assert_eq!(
        fd_identity(sub.as_raw_fd()).unwrap(),
        path_identity(&home.path().join("sub"))
    );
    let error = open_at_no_follow(&dir, ".", libc::O_RDONLY).expect_err("dot without O_DIRECTORY");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(error.to_string(), "name must be one path component");
}

#[test]
fn open_at_no_follow_adds_close_on_exec_and_no_follow_to_the_flags() {
    let (home, dir) = fixture();
    let mut file = open_at_no_follow(&dir, "file", libc::O_WRONLY | libc::O_APPEND).expect("open");
    assert!(close_on_exec(file.as_raw_fd()));
    file.write_all(b"+")
        .expect("append through O_WRONLY|O_APPEND");
    assert_eq!(
        std::fs::read(home.path().join("file")).unwrap(),
        b"content+"
    );
    let file =
        open_at_no_follow(&dir, "file", libc::O_RDONLY | libc::O_CLOEXEC).expect("O_CLOEXEC");
    assert!(close_on_exec(file.as_raw_fd()));
    let error = open_at_no_follow(&dir, "file-link", libc::O_RDONLY).expect_err("symlink");
    assert_eq!(error.raw_os_error(), Some(libc::ELOOP), "{error}");
}

#[test]
fn create_at_no_follow_creates_with_mode_and_adds_the_fixed_flags() {
    let (home, dir) = fixture();
    // O_CREAT passed by the caller as well must still create the file.
    let mut file = create_at_no_follow(
        &dir,
        "new",
        libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )
    .expect("create");
    assert!(close_on_exec(file.as_raw_fd()));
    file.write_all(b"new").expect("write");
    let metadata = std::fs::symlink_metadata(home.path().join("new")).expect("created");
    assert!(metadata.is_file());
    assert_eq!(metadata.mode() & 0o777, 0o600);
    assert_eq!(std::fs::read(home.path().join("new")).unwrap(), b"new");
    // Without O_NOFOLLOW the open would follow the symlink to `file`.
    let error = create_at_no_follow(&dir, "file-link", libc::O_WRONLY, 0o600).expect_err("symlink");
    assert_eq!(error.raw_os_error(), Some(libc::ELOOP), "{error}");
    let error = create_at_no_follow(&dir, "new", libc::O_RDWR | libc::O_EXCL, 0o600)
        .expect_err("exclusive");
    assert_eq!(error.raw_os_error(), Some(libc::EEXIST), "{error}");
}

#[test]
fn open_dir_no_follow_refuses_files_and_symlinks() {
    let (home, _dir) = fixture();
    let dir = open_dir_no_follow(&home.path().join("sub")).expect("directory");
    assert!(close_on_exec(dir.fd()));
    assert_eq!(
        fd_identity(dir.fd()).unwrap(),
        path_identity(&home.path().join("sub"))
    );
    let error = open_dir_no_follow(&home.path().join("file")).expect_err("file");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR), "{error}");
    let error = open_dir_no_follow(&home.path().join("sub-link")).expect_err("symlink");
    assert!(is_eloop(&error) || is_enotdir(&error), "{error}");
    // The refusal must not come from following the link: the target opens.
    assert!(open_dir_no_follow(&home.path().join("sub")).is_ok());
}

#[test]
fn open_dir_at_no_follow_opens_dot_and_subdirectories_only() {
    let (home, dir) = fixture();
    let this = open_dir_at_no_follow(&dir, ".").expect("dot");
    assert!(close_on_exec(this.fd()));
    assert_eq!(fd_identity(this.fd()).unwrap(), path_identity(home.path()));
    let sub = open_dir_at_no_follow(&dir, "sub").expect("sub");
    assert!(close_on_exec(sub.fd()));
    assert_eq!(
        fd_identity(sub.fd()).unwrap(),
        path_identity(&home.path().join("sub"))
    );
    let error = open_dir_at_no_follow(&dir, "file").expect_err("file");
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR), "{error}");
    let error = open_dir_at_no_follow(&dir, "sub-link").expect_err("symlink");
    assert!(is_eloop(&error) || is_enotdir(&error), "{error}");
    let error = open_dir_at_no_follow(&dir, "..").expect_err("parent");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn mkdir_at_creates_with_mode_and_returns_eexist() {
    let (home, dir) = fixture();
    mkdir_at(&dir, "made", 0o700).expect("mkdir");
    let metadata = std::fs::symlink_metadata(home.path().join("made")).expect("created");
    assert!(metadata.is_dir());
    assert_eq!(metadata.mode() & 0o777, 0o700);
    let error = mkdir_at(&dir, "made", 0o700).expect_err("exists");
    assert_eq!(error.raw_os_error(), Some(libc::EEXIST), "{error}");
}

#[test]
fn exists_at_no_follow_reports_presence_absence_and_other_errors() {
    let (home, dir) = fixture();
    assert!(exists_at_no_follow(&dir, "file").expect("file"));
    assert!(exists_at_no_follow(&dir, "sub").expect("sub"));
    std::os::unix::fs::symlink("missing", home.path().join("dangling")).expect("dangling");
    assert!(exists_at_no_follow(&dir, "dangling").expect("dangling link"));
    assert!(!exists_at_no_follow(&dir, "missing").expect("missing"));
    let error = exists_at_no_follow(&closed_dir(), "file").expect_err("closed descriptor");
    assert_eq!(error.raw_os_error(), Some(libc::EBADF), "{error}");
}

#[test]
fn rename_at_replaces_and_reports_a_missing_source() {
    let (home, dir) = fixture();
    std::fs::write(home.path().join("staged"), b"staged").expect("staged");
    rename_at(&dir, "staged", "file").expect("rename");
    assert_eq!(std::fs::read(home.path().join("file")).unwrap(), b"staged");
    assert!(!home.path().join("staged").exists());
    let error = rename_at(&dir, "staged", "file").expect_err("missing source");
    assert_eq!(error.raw_os_error(), Some(libc::ENOENT), "{error}");
    assert_eq!(std::fs::read(home.path().join("file")).unwrap(), b"staged");
}

#[test]
fn sync_dir_succeeds_on_an_open_directory_and_reports_ebadf() {
    let (_home, dir) = fixture();
    sync_dir(&dir).expect("sync");
    let error = sync_dir(&closed_dir()).expect_err("closed descriptor");
    assert_eq!(error.raw_os_error(), Some(libc::EBADF), "{error}");
}

#[test]
fn unlink_at_removes_one_name_and_reports_enoent() {
    let (home, dir) = fixture();
    unlink_at(&dir, "file-link").expect("unlink symlink");
    assert!(std::fs::symlink_metadata(home.path().join("file-link")).is_err());
    assert_eq!(std::fs::read(home.path().join("file")).unwrap(), b"content");
    unlink_at(&dir, "file").expect("unlink file");
    assert!(!home.path().join("file").exists());
    let error = unlink_at(&dir, "file").expect_err("missing");
    assert_eq!(error.raw_os_error(), Some(libc::ENOENT), "{error}");
}

#[test]
fn remove_tree_at_no_follow_removes_a_tree_without_following_links() {
    let (home, dir) = fixture();
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("kept"), b"kept").expect("outside file");
    let tree = home.path().join("tree");
    std::fs::create_dir_all(tree.join("a/b")).expect("tree");
    std::fs::write(tree.join("a/b/leaf"), b"leaf").expect("leaf");
    std::fs::write(tree.join("top"), b"top").expect("top");
    std::os::unix::fs::symlink(outside.path(), tree.join("a/out")).expect("link");
    remove_tree_at_no_follow(&dir, "tree").expect("remove tree");
    assert!(std::fs::symlink_metadata(&tree).is_err());
    assert_eq!(std::fs::read(outside.path().join("kept")).unwrap(), b"kept");
    // A symlink to a directory is removed as a name, its target stays.
    remove_tree_at_no_follow(&dir, "sub-link").expect("remove link");
    assert!(std::fs::symlink_metadata(home.path().join("sub-link")).is_err());
    assert!(home.path().join("sub").is_dir());
    remove_tree_at_no_follow(&dir, "sub").expect("remove empty directory");
    assert!(std::fs::symlink_metadata(home.path().join("sub")).is_err());
    remove_tree_at_no_follow(&dir, "absent").expect("missing name is accepted");
}
