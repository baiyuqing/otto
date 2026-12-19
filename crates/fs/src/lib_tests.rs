//! Unit tests for the items defined in `lib.rs`: `clean_go_path`,
//! `PosixPublish`, `publish_file` and `open_parent`.

use super::*;
use std::os::fd::OwnedFd;

/// Go `path/filepath.Clean` results. Most rows are Go's own `cleantests`
/// table (src/path/filepath/path_test.go); the rows after it cover names that
/// start with dots but are not `.` or `..`.
///
/// The first three rows are ordered on purpose: "a", "//a" and "abc/../d" end
/// the test (with a failed assertion, an arithmetic overflow panic or a loop
/// that does not allocate) for the variants of the loop that would otherwise
/// allocate without bound on the later rows.
const CLEAN_CASES: &[(&str, &str)] = &[
    ("a", "a"),
    ("//a", "/a"),
    ("abc/../d", "d"),
    ("", "."),
    ("abc", "abc"),
    ("abc/def", "abc/def"),
    ("a/b/c", "a/b/c"),
    (".", "."),
    ("..", ".."),
    ("../..", "../.."),
    ("../../abc", "../../abc"),
    ("/abc", "/abc"),
    ("/", "/"),
    ("abc/", "abc"),
    ("abc/def/", "abc/def"),
    ("a/b/c/", "a/b/c"),
    ("./", "."),
    ("../", ".."),
    ("/abc/", "/abc"),
    ("abc//def//ghi", "abc/def/ghi"),
    ("//abc", "/abc"),
    ("///abc", "/abc"),
    ("//abc//", "/abc"),
    ("abc//", "abc"),
    ("abc/./def", "abc/def"),
    ("/./abc/def", "/abc/def"),
    ("abc/.", "abc"),
    ("abc/def/ghi/../jkl", "abc/def/jkl"),
    ("abc/def/../ghi/../jkl", "abc/jkl"),
    ("abc/def/..", "abc"),
    ("abc/def/../..", "."),
    ("/abc/def/../..", "/"),
    ("abc/def/../../..", ".."),
    ("/abc/def/../../..", "/"),
    ("abc/def/../../../ghi/jkl/../../../mno", "../../mno"),
    ("/../abc", "/abc"),
    ("a/../b:/../../c", "../c"),
    ("abc/./../def", "def"),
    ("abc//./../def", "def"),
    ("abc/../../././../def", "../../def"),
    ("./a", "a"),
    ("/..", "/"),
    ("/abc/..", "/"),
    ("../a/..", ".."),
    ("ab/../c", "c"),
    (".a", ".a"),
    (".hidden", ".hidden"),
    ("..a", "..a"),
    ("...", "..."),
    ("a/.b", "a/.b"),
    ("a/..b", "a/..b"),
    ("a/.b/c", "a/.b/c"),
    ("/.a/..b", "/.a/..b"),
];

#[test]
fn clean_go_path_matches_go_filepath_clean() {
    for (input, want) in CLEAN_CASES {
        assert_eq!(clean_go_path(input), *want, "clean_go_path({input:?})");
    }
}

fn target<'a>(name: &'a str, temp: &'a str, mode: PublishMode) -> Publish<'a> {
    Publish {
        name,
        temp,
        permissions: 0o640,
        mode,
    }
}

fn mode_bits(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o7777
}

#[test]
fn publish_file_writes_the_destination_with_exact_permissions() {
    let home = tempfile::tempdir().expect("temp dir");
    let dir = open_dir_no_follow(home.path()).expect("dir");
    let publish = target("settings.toml", ".settings.toml.tmp", PublishMode::Replace);

    publish_file(&dir, &publish, b"key = 1\n", &PosixPublish).expect("publish");

    assert_eq!(
        std::fs::read(home.path().join("settings.toml")).expect("read"),
        b"key = 1\n"
    );
    assert_eq!(mode_bits(&home.path().join("settings.toml")), 0o640);
    assert!(!home.path().join(".settings.toml.tmp").exists());
}

#[test]
fn publish_file_replace_overwrites_an_existing_destination() {
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::write(home.path().join("state"), b"old contents").expect("old");
    let dir = open_dir_no_follow(home.path()).expect("dir");

    publish_file(
        &dir,
        &target("state", "state.tmp", PublishMode::Replace),
        b"new",
        &PosixPublish,
    )
    .expect("publish");

    assert_eq!(
        std::fs::read(home.path().join("state")).expect("read"),
        b"new"
    );
    assert!(!home.path().join("state.tmp").exists());
}

#[test]
fn publish_file_exclusive_refuses_an_existing_destination() {
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::write(home.path().join("state"), b"old").expect("old");
    let dir = open_dir_no_follow(home.path()).expect("dir");

    let error = publish_file(
        &dir,
        &target("state", "state.tmp", PublishMode::Exclusive),
        b"new",
        &PosixPublish,
    )
    .expect_err("occupied destination");

    assert_eq!(error.step, PublishStep::Rename);
    assert!(!error.committed);
    assert_eq!(error.source.raw_os_error(), Some(libc::EEXIST));
    assert_eq!(
        std::fs::read(home.path().join("state")).expect("read"),
        b"old"
    );
    assert!(!home.path().join("state.tmp").exists());

    publish_file(
        &dir,
        &target("fresh", "fresh.tmp", PublishMode::Exclusive),
        b"created",
        &PosixPublish,
    )
    .expect("absent destination");
    assert_eq!(
        std::fs::read(home.path().join("fresh")).expect("read"),
        b"created"
    );
}

/// `create_temp` is exclusive: an existing file at the temporary name fails
/// the call with `EEXIST` at `CreateTemp` and is left as it was.
#[test]
fn publish_file_refuses_an_existing_temporary_file() {
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::write(home.path().join("state.tmp"), b"other writer").expect("temp");
    let dir = open_dir_no_follow(home.path()).expect("dir");

    let error = publish_file(
        &dir,
        &target("state", "state.tmp", PublishMode::Replace),
        b"new",
        &PosixPublish,
    )
    .expect_err("temp exists");

    assert_eq!(error.step, PublishStep::CreateTemp);
    assert!(!error.committed);
    assert_eq!(error.source.raw_os_error(), Some(libc::EEXIST));
    assert_eq!(
        std::fs::read(home.path().join("state.tmp")).expect("temp kept"),
        b"other writer"
    );
    assert!(!home.path().join("state").exists());
}

/// The file `create_temp` returns is open for writing and carries exactly the
/// requested permission bits.
#[test]
fn posix_create_temp_returns_a_writable_file() {
    let home = tempfile::tempdir().expect("temp dir");
    let dir = open_dir_no_follow(home.path()).expect("dir");
    let publish = target("state", "state.tmp", PublishMode::Replace);

    let mut file = PosixPublish.create_temp(&dir, &publish).expect("create");
    PosixPublish
        .write_all(&publish, &mut file, b"staged")
        .expect("write");
    drop(file);

    assert_eq!(
        std::fs::read(home.path().join("state.tmp")).expect("read"),
        b"staged"
    );
    assert_eq!(mode_bits(&home.path().join("state.tmp")), 0o640);
}

fn pipe_ends() -> (OwnedFd, OwnedFd) {
    nix::unistd::pipe().expect("pipe")
}

/// `write_all` reports the error of the underlying write; a read-only
/// descriptor fails with `EBADF`.
#[test]
fn posix_write_all_reports_the_write_error() {
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::write(home.path().join("read-only"), b"").expect("file");
    let mut file = File::open(home.path().join("read-only")).expect("open");

    let error = PosixPublish
        .write_all(&target("a", "b", PublishMode::Replace), &mut file, b"x")
        .expect_err("read-only descriptor");

    assert_eq!(error.raw_os_error(), Some(libc::EBADF));
}

/// `sync_file` and `sync_dir` report the OS error of the sync call instead of
/// returning `Ok`; a pipe descriptor cannot be synced.
#[test]
fn posix_sync_calls_report_the_os_error() {
    let (read_end, _write_end) = pipe_ends();
    let file = File::from(read_end);
    let error = PosixPublish
        .sync_file(&target("a", "b", PublishMode::Replace), &file)
        .expect_err("pipe cannot be synced");
    assert!(error.raw_os_error().is_some(), "{error:?}");

    let (read_end, _write_end) = pipe_ends();
    let dir = Dir::from(read_end);
    let error = PosixPublish
        .sync_dir(&dir, "a")
        .expect_err("pipe cannot be synced");
    assert_eq!(error.raw_os_error(), Some(libc::EINVAL), "{error:?}");
}

/// `rename` with `Replace` moves the temporary name over the destination.
#[test]
fn posix_rename_moves_the_temporary_file() {
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::write(home.path().join("state.tmp"), b"staged").expect("temp");
    std::fs::write(home.path().join("state"), b"old").expect("old");
    let dir = open_dir_no_follow(home.path()).expect("dir");

    PosixPublish
        .rename(&dir, &target("state", "state.tmp", PublishMode::Replace))
        .expect("rename");

    assert_eq!(
        std::fs::read(home.path().join("state")).expect("read"),
        b"staged"
    );
    assert!(!home.path().join("state.tmp").exists());
}

fn sorted_names(dir: &Dir) -> Vec<String> {
    let mut names = read_directory_names(dir, 100_000).expect("list directory");
    names.sort();
    names
}

#[test]
fn open_parent_opens_the_directory_that_holds_the_path() {
    let home = tempfile::tempdir().expect("temp dir");
    let nested = home.path().join("nested");
    std::fs::create_dir(&nested).expect("nested");
    std::fs::write(nested.join("marker"), b"").expect("marker");
    let path = nested.join("file.txt");

    let (dir, name) = open_parent(&path).expect("open parent");

    assert_eq!(name, "file.txt");
    assert_eq!(sorted_names(&dir), ["marker"]);
}

/// A bare file name lives in the working directory.
#[test]
fn open_parent_of_a_bare_name_is_the_working_directory() {
    let (dir, name) = open_parent(Path::new("file.txt")).expect("open parent");

    assert_eq!(name, "file.txt");
    let mut expected: Vec<String> = std::fs::read_dir(".")
        .expect("read working directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("UTF-8")
        })
        .collect();
    expected.sort();
    assert_eq!(sorted_names(&dir), expected);
}

/// The parent is opened with `O_DIRECTORY`: a regular file in the parent
/// position fails with `ENOTDIR`.
#[test]
fn open_parent_refuses_a_regular_file_as_parent() {
    let home = tempfile::tempdir().expect("temp dir");
    let regular = home.path().join("regular");
    std::fs::write(&regular, b"").expect("file");

    let error = open_parent(&regular.join("child")).expect_err("not a directory");

    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
}
