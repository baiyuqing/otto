//! Tests for the second half of `posix.rs`: recursive removal, `link_at`
//! through `publish_journal`, `fchmod_dir`, `file_identity`, the errno
//! predicates, `read_directory_names` and the `FileRoot` and `JournalFile`
//! implementations of `Dir` and `File`.

use super::*;
use crate::files::{FileDriver, FileRoot, JournalFile, JournalOpen};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

fn mode_of(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .expect("stat")
        .permissions()
        .mode()
        & 0o777
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

/// A `Dir` holding descriptor -1: every syscall on it fails with `EBADF`.
fn invalid_dir() -> Dir {
    Dir(-1)
}

#[test]
fn remove_tree_removes_nested_directories_files_and_symlinks() {
    let home = tempfile::tempdir().expect("home");
    let tree = home.path().join("tree");
    std::fs::create_dir_all(tree.join("a/b")).expect("dirs");
    std::fs::write(tree.join("a/b/file"), b"x").expect("file");
    std::fs::write(tree.join("top"), b"y").expect("file");
    std::fs::create_dir(home.path().join("kept")).expect("kept");
    std::fs::write(home.path().join("kept/content"), b"kept").expect("kept content");
    std::os::unix::fs::symlink(home.path().join("kept"), tree.join("link")).expect("symlink");
    let root = open_dir_no_follow(home.path()).expect("root");

    remove_tree_at_no_follow(&root, "tree").expect("remove tree");

    assert!(!tree.exists());
    assert_eq!(
        std::fs::read(home.path().join("kept/content")).expect("symlink target untouched"),
        b"kept"
    );
}

#[test]
fn remove_tree_accepts_a_missing_name() {
    let home = tempfile::tempdir().expect("home");
    let root = open_dir_no_follow(home.path()).expect("root");
    remove_tree_at_no_follow(&root, "absent").expect("missing name is accepted");
}

#[test]
fn remove_tree_unlinks_a_file_and_a_symlink_without_following_it() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("file"), b"x").expect("file");
    std::fs::create_dir(home.path().join("target")).expect("target");
    std::fs::write(home.path().join("target/content"), b"t").expect("target content");
    std::os::unix::fs::symlink(home.path().join("target"), home.path().join("link"))
        .expect("symlink");
    let root = open_dir_no_follow(home.path()).expect("root");

    remove_tree_at_no_follow(&root, "file").expect("remove file");
    remove_tree_at_no_follow(&root, "link").expect("remove symlink");

    assert!(std::fs::symlink_metadata(home.path().join("file")).is_err());
    assert!(std::fs::symlink_metadata(home.path().join("link")).is_err());
    assert_eq!(
        std::fs::read(home.path().join("target/content")).expect("target kept"),
        b"t"
    );
}

/// A directory that cannot be opened (mode 000) returns the open error,
/// `EACCES`, and is neither unlinked nor reported as removed.
#[test]
fn remove_tree_propagates_an_open_error_other_than_missing_or_not_a_directory() {
    let home = tempfile::tempdir().expect("home");
    let locked = home.path().join("locked");
    std::fs::create_dir(&locked).expect("locked");
    set_mode(&locked, 0o000);
    let root = open_dir_no_follow(home.path()).expect("root");

    let result = remove_tree_at_no_follow(&root, "locked");
    set_mode(&locked, 0o700);

    assert_eq!(
        result.expect_err("open refused").raw_os_error(),
        Some(libc::EACCES)
    );
    assert!(locked.is_dir());
}

/// The final `unlinkat(AT_REMOVEDIR)` fails with `EACCES` when the parent is
/// not writable; the error is returned after the children are removed.
#[test]
fn remove_tree_propagates_the_rmdir_error() {
    let home = tempfile::tempdir().expect("home");
    let parent = home.path().join("parent");
    std::fs::create_dir_all(parent.join("victim")).expect("dirs");
    std::fs::write(parent.join("victim/file"), b"x").expect("file");
    let root = open_dir_no_follow(&parent).expect("root");
    set_mode(&parent, 0o500);

    let result = remove_tree_at_no_follow(&root, "victim");
    set_mode(&parent, 0o700);

    assert_eq!(
        result.expect_err("rmdir refused").raw_os_error(),
        Some(libc::EACCES)
    );
    assert!(parent.join("victim").is_dir());
    assert_eq!(
        std::fs::read_dir(parent.join("victim"))
            .expect("list")
            .count(),
        0
    );
}

#[test]
fn fchmod_dir_sets_mode_0700() {
    let home = tempfile::tempdir().expect("home");
    let path = home.path().join("dir");
    std::fs::create_dir(&path).expect("dir");
    set_mode(&path, 0o755);
    let dir = open_dir_no_follow(&path).expect("open");

    fchmod_dir(&dir).expect("fchmod");

    assert_eq!(mode_of(&path), 0o700);
}

#[test]
fn fchmod_dir_returns_the_syscall_error() {
    let error = fchmod_dir(&invalid_dir()).expect_err("bad descriptor");
    assert_eq!(error.raw_os_error(), Some(libc::EBADF));
}

#[test]
fn file_identity_is_the_device_and_inode_pair() {
    let home = tempfile::tempdir().expect("home");
    let (a, b, c) = (
        home.path().join("a"),
        home.path().join("b"),
        home.path().join("c"),
    );
    std::fs::write(&a, b"a").expect("a");
    std::fs::hard_link(&a, &b).expect("link");
    std::fs::write(&c, b"c").expect("c");
    let meta_a = std::fs::metadata(&a).expect("a");

    assert_eq!(file_identity(&meta_a), (meta_a.dev(), meta_a.ino()));
    assert_eq!(
        file_identity(&meta_a),
        file_identity(&std::fs::metadata(&b).expect("b"))
    );
    assert_ne!(
        file_identity(&meta_a),
        file_identity(&std::fs::metadata(&c).expect("c"))
    );
}

#[test]
fn errno_predicates_match_only_their_errno() {
    type Predicate = fn(&io::Error) -> bool;
    let cases: [(Predicate, i32); 3] = [
        (is_eloop, libc::ELOOP),
        (is_enotdir, libc::ENOTDIR),
        (is_enoent, libc::ENOENT),
    ];
    for (predicate, errno) in cases {
        assert!(predicate(&io::Error::from_raw_os_error(errno)), "{errno}");
        for other in [libc::ELOOP, libc::ENOTDIR, libc::ENOENT, libc::EACCES] {
            if other != errno {
                assert!(!predicate(&io::Error::from_raw_os_error(other)), "{other}");
            }
        }
        assert!(!predicate(&io::Error::other("no errno")));
    }
}

#[test]
fn read_directory_names_lists_entries_without_dot_entries() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("file"), b"").expect("file");
    std::fs::create_dir(home.path().join("dir")).expect("dir");
    std::fs::write(home.path().join(".hidden"), b"").expect("hidden");
    let dir = open_dir_no_follow(home.path()).expect("open");

    assert_eq!(
        sorted(read_directory_names(&dir, 3).expect("list at the limit")),
        [".hidden", "dir", "file"]
    );
    let error = read_directory_names(&dir, 2).expect_err("over the limit");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "directory entry limit exceeded");

    let empty = tempfile::tempdir().expect("empty");
    let empty = open_dir_no_follow(empty.path()).expect("open empty");
    assert_eq!(
        read_directory_names(&empty, 0).expect("empty"),
        Vec::<String>::new()
    );
}

/// Each call closes its directory stream. 1000 calls with a leaked descriptor
/// each would add 1000 entries to `/dev/fd`; other tests running in parallel
/// hold far fewer than 500.
#[test]
fn read_directory_names_closes_its_stream() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("file"), b"").expect("file");
    let dir = open_dir_no_follow(home.path()).expect("open");
    let open_descriptors = || std::fs::read_dir("/dev/fd").expect("/dev/fd").count();
    let before = open_descriptors();
    for _ in 0..1000 {
        assert_eq!(read_directory_names(&dir, 1).expect("list"), ["file"]);
    }
    let after = open_descriptors();
    assert!(after < before + 500, "before {before}, after {after}");
}

#[test]
fn file_root_lists_and_creates_directories_with_mode_0700() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("entry"), b"").expect("entry");
    let root = PosixDriver.open_root(home.path()).expect("root");

    root.create_directory("made").expect("create");

    assert!(home.path().join("made").is_dir());
    assert_eq!(mode_of(&home.path().join("made")), 0o700);
    assert_eq!(sorted(root.list_names(2).expect("list")), ["entry", "made"]);
    assert_eq!(
        root.create_directory("made")
            .expect_err("exists")
            .raw_os_error(),
        Some(libc::EEXIST)
    );
}

/// A read-only open uses `O_NONBLOCK`, so a FIFO in place of a journal is
/// refused at once instead of blocking until a writer appears.
#[test]
fn open_journal_read_only_refuses_a_fifo_without_blocking() {
    let home = tempfile::tempdir().expect("home");
    let fifo = home.path().join("fifo");
    let c = CString::new(fifo.as_os_str().as_bytes()).expect("path");
    // SAFETY: c is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let root_path = home.path().to_path_buf();
    let (sender, receiver) = std::sync::mpsc::channel();
    let opener = std::thread::spawn(move || {
        let root = PosixDriver.open_root(&root_path).expect("root");
        let result = root.open_journal("fifo", JournalOpen::ReadOnly).map(|_| ());
        sender.send(result).expect("send");
    });
    let result = match receiver.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(result) => result,
        Err(_) => {
            // Opening the write side releases the blocked read-only open.
            let _writer = open_no_follow(&fifo, libc::O_WRONLY | libc::O_NONBLOCK);
            opener.join().expect("opener");
            panic!("read-only journal open blocked on a FIFO");
        }
    };
    opener.join().expect("opener");
    let error = result.expect_err("FIFO refused");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(error.to_string(), "journal is not a regular file");
}

#[test]
fn open_journal_read_write_allows_writes_to_an_existing_journal() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("journal"), b"abc").expect("journal");
    let root = PosixDriver.open_root(home.path()).expect("root");

    let mut journal = root
        .open_journal("journal", JournalOpen::ReadWrite)
        .expect("open");
    journal.write_all(b"xy").expect("write");
    journal.seek(SeekFrom::Start(0)).expect("seek");
    let mut bytes = Vec::new();
    journal.read_to_end(&mut bytes).expect("read");

    assert_eq!(bytes, b"xyc");
    assert_eq!(
        std::fs::read(home.path().join("journal")).expect("on disk"),
        b"xyc"
    );
}

#[test]
fn remove_journal_unlinks_the_name() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("journal"), b"x").expect("journal");
    let root = PosixDriver.open_root(home.path()).expect("root");

    root.remove_journal("journal").expect("remove");

    assert!(!home.path().join("journal").exists());
    assert_eq!(
        root.remove_journal("journal")
            .expect_err("missing")
            .raw_os_error(),
        Some(libc::ENOENT)
    );
}

#[test]
fn publish_journal_gives_the_temp_file_its_name_and_removes_temp() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("temp"), b"records").expect("temp");
    let root = PosixDriver.open_root(home.path()).expect("root");

    root.publish_journal("temp", "journal").expect("publish");

    assert_eq!(
        std::fs::read(home.path().join("journal")).expect("published"),
        b"records"
    );
    assert!(!home.path().join("temp").exists());
}

#[test]
fn publish_journal_refuses_an_existing_name_and_keeps_both_files() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("temp"), b"new").expect("temp");
    std::fs::write(home.path().join("journal"), b"old").expect("journal");
    let root = PosixDriver.open_root(home.path()).expect("root");

    let error = root
        .publish_journal("temp", "journal")
        .expect_err("existing name");

    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(error.raw_os_error(), Some(libc::EEXIST));
    assert_eq!(
        std::fs::read(home.path().join("temp")).expect("temp"),
        b"new"
    );
    assert_eq!(
        std::fs::read(home.path().join("journal")).expect("journal"),
        b"old"
    );
}

#[test]
fn file_root_sync_all_returns_the_fsync_error() {
    let error = FileRoot::sync_all(&invalid_dir()).expect_err("bad descriptor");
    assert_eq!(error.raw_os_error(), Some(libc::EBADF));
}

#[test]
fn is_close_on_exec_reports_the_descriptor_flag() {
    let home = tempfile::tempdir().expect("home");
    let root = PosixDriver.open_root(home.path()).expect("root");
    let journal = root
        .open_journal("journal", JournalOpen::CreateNew)
        .expect("create");
    assert!(journal.is_close_on_exec().expect("journal flag"));

    let file = File::open(home.path().join("journal")).expect("open");
    // SAFETY: the descriptor stays open through fcntl; clearing FD_CLOEXEC
    // affects only this descriptor.
    assert_eq!(
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) },
        0
    );
    assert!(!JournalFile::is_close_on_exec(&file).expect("cleared flag"));
}

#[test]
fn journal_lock_exclusive_holds_the_advisory_lock() {
    let home = tempfile::tempdir().expect("home");
    let root = PosixDriver.open_root(home.path()).expect("root");
    let journal = root
        .open_journal("journal", JournalOpen::CreateNew)
        .expect("create");

    journal.lock_exclusive().expect("lock");

    let other = open_no_follow(&home.path().join("journal"), libc::O_RDONLY).expect("second open");
    let error = try_lock_exclusive(&other).expect_err("already locked");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    drop(journal);
    try_lock_exclusive(&other).expect("released on drop");
}

#[test]
fn journal_set_len_truncates_the_file() {
    let home = tempfile::tempdir().expect("home");
    std::fs::write(home.path().join("journal"), b"abcdef").expect("journal");
    let root = PosixDriver.open_root(home.path()).expect("root");
    let journal = root
        .open_journal("journal", JournalOpen::ReadWrite)
        .expect("open");

    journal.set_len(3).expect("truncate");

    assert_eq!(journal.metadata().expect("metadata").len(), 3);
    assert_eq!(
        std::fs::read(home.path().join("journal")).expect("on disk"),
        b"abc"
    );
}

/// `File::sync_all` on the read end of a pipe fails; the `JournalFile`
/// implementation returns that error instead of reporting success.
#[test]
fn journal_sync_all_returns_the_sync_error() {
    let mut fds = [0; 2];
    // SAFETY: fds points at storage for two descriptors.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // SAFETY: both descriptors are fresh and each is owned by one File.
    let (read_end, _write_end) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
    let expected = File::sync_all(&read_end).expect_err("pipe cannot be synced");

    let error = JournalFile::sync_all(&read_end).expect_err("pipe cannot be synced");

    assert_eq!(error.raw_os_error(), expected.raw_os_error());
    assert!(error.raw_os_error().is_some());
}
