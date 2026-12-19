//! Tests for `SqliteDriver::open` path preparation, open flags and `enable_wal`.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;

/// Formats an open result as `Ok` or as the `Debug` text of the error.
pub(super) fn outcome<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => "Ok".into(),
        Err(error) => format!("{error:?}"),
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn options(read_only: bool, policy: OpenPolicy) -> OpenOptions {
    OpenOptions { read_only, policy }
}

/// Creates a SQLite database in rollback-journal mode with one table.
fn create_rollback_database(path: &Path) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(path).unwrap();
    connection
        .execute_batch("CREATE TABLE items(value INTEGER)")
        .unwrap();
    connection
}

fn journal_mode(path: &Path) -> String {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap()
}

/// Runs `open` on another thread and waits at most `limit` for its outcome.
fn open_within(path: &Path, options: OpenOptions, limit: Duration) -> Option<String> {
    let (sender, receiver) = mpsc::channel();
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = sender.send(outcome(SqliteDriver.open(&path, options)));
    });
    receiver.recv_timeout(limit).ok()
}

#[test]
fn existing_policy_rejects_memory_database() {
    assert_eq!(
        outcome(SqliteDriver.open(Path::new(":memory:"), options(false, OpenPolicy::Existing))),
        "Unavailable"
    );
}

#[test]
fn existing_policy_opens_an_existing_database_without_changing_its_mode() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("existing.db");
    drop(create_rollback_database(&path));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    let connection = SqliteDriver
        .open(&path, options(false, OpenPolicy::Existing))
        .unwrap();
    connection
        .execute("INSERT INTO items(value) VALUES (1)", Params(vec![]))
        .unwrap();

    assert_eq!(mode(&path), 0o644);
    assert!(journal_mode(&path).eq_ignore_ascii_case("wal"));
}

#[test]
fn existing_policy_on_empty_file_is_incompatible_schema() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("empty.db");
    std::fs::File::create(&path).unwrap();
    assert_eq!(
        outcome(SqliteDriver.open(&path, options(false, OpenPolicy::Existing))),
        "IncompatibleSchema"
    );
}

#[test]
fn create_policy_creates_missing_parents_with_mode_0700_and_file_with_mode_0600() {
    let directory = tempfile::tempdir().unwrap();
    let outer = directory.path().join("outer");
    let inner = outer.join("inner");
    let path = inner.join("new.db");

    let connection = SqliteDriver.open(&path, OpenOptions::default()).unwrap();
    connection
        .execute_batch("CREATE TABLE items(value INTEGER)")
        .unwrap();

    assert_eq!(mode(&outer), 0o700);
    assert_eq!(mode(&inner), 0o700);
    assert_eq!(mode(&path), 0o600);
    assert!(journal_mode(&path).eq_ignore_ascii_case("wal"));
}

#[test]
fn create_policy_sets_mode_0600_on_an_existing_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("loose.db");
    std::fs::File::create(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    SqliteDriver.open(&path, OpenOptions::default()).unwrap();

    assert_eq!(mode(&path), 0o600);
}

#[test]
fn read_only_open_leaves_file_mode_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("shared.db");
    drop(create_rollback_database(&path));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    SqliteDriver
        .open(&path, options(true, OpenPolicy::CreateIfMissing))
        .unwrap();

    assert_eq!(mode(&path), 0o644);
}

#[test]
fn read_only_open_creates_no_missing_parent() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("absent");
    let result = SqliteDriver.open(
        &parent.join("x.db"),
        options(true, OpenPolicy::CreateIfMissing),
    );
    assert_eq!(outcome(result), "Unavailable");
    assert!(!parent.exists());
}

#[test]
fn existing_policy_creates_no_missing_parent() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("absent");
    let result = SqliteDriver.open(&parent.join("x.db"), options(false, OpenPolicy::Existing));
    assert_eq!(outcome(result), "Unavailable");
    assert!(!parent.exists());
}

#[test]
fn open_refuses_a_symbolic_link_to_a_database() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target.db");
    drop(create_rollback_database(&target));
    let link = directory.path().join("link.db");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    assert_eq!(
        outcome(SqliteDriver.open(&link, OpenOptions::default())),
        "Unavailable"
    );
    assert!(!directory.path().join("link.db-wal").exists());
}

#[test]
#[allow(unsafe_code)] // libc::mkfifo creates the FIFO fixture.
fn read_only_open_of_a_fifo_returns_without_waiting_for_a_writer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pipe.db");
    let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: `c_path` is a NUL-terminated path inside the temporary directory.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

    let result = open_within(
        &path,
        options(true, OpenPolicy::CreateIfMissing),
        Duration::from_secs(5),
    );
    if result.is_none() {
        // A blocking open waits for a writer; opening one ends that wait so
        // the thread finishes before the test reports the failure.
        drop(std::fs::OpenOptions::new().write(true).open(&path));
        panic!("open of a FIFO blocked for 5 s");
    }
    assert_eq!(result.unwrap(), "Unavailable");
}

#[test]
fn open_retries_the_wal_switch_while_another_connection_holds_the_write_lock() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("locked.db");
    let blocker = create_rollback_database(&path);
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        blocker.execute_batch("COMMIT").unwrap();
    });

    let result = open_within(&path, OpenOptions::default(), Duration::from_secs(10));
    release.join().unwrap();

    assert_eq!(result.as_deref(), Some("Ok"));
    assert!(journal_mode(&path).eq_ignore_ascii_case("wal"));
}

#[test]
fn open_of_a_non_database_file_fails_without_retrying() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("text.db");
    std::fs::write(&path, b"plain text, not a SQLite header ".repeat(128)).unwrap();

    // The WAL retry deadline is 5 s; an error other than SQLITE_BUSY must
    // return before it.
    let result = open_within(&path, OpenOptions::default(), Duration::from_secs(2));
    assert_eq!(result.as_deref(), Some("NotAdb(\"invalid database\")"));
}

#[test]
fn enable_wal_rejects_a_database_that_stays_out_of_wal_mode() {
    // An in-memory database answers `PRAGMA journal_mode=WAL` with "memory".
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    assert_eq!(outcome(enable_wal(&connection)), "Unavailable");
}
