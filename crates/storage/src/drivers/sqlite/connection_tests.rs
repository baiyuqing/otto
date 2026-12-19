//! Tests for `SqliteConnection` settings, commit classification, checkpoint
//! and the mapping of `rusqlite` errors to `Error`.
use super::open_tests::outcome;
use super::*;

fn open_memory() -> Box<dyn SqlConnection> {
    SqliteDriver
        .open(Path::new(":memory:"), OpenOptions::default())
        .expect("open")
}

fn single_integer(connection: &dyn SqlConnection, sql: &str) -> i64 {
    let mut statement = connection.prepare(sql).expect("prepare");
    let mut rows = statement.query(Params(vec![])).expect("query");
    let row = rows.next().expect("next").expect("one row");
    row.get::<i64>(0).expect("integer")
}

fn wal_size(database: &Path) -> u64 {
    let mut name = database.as_os_str().to_owned();
    name.push("-wal");
    std::fs::metadata(Path::new(&name)).unwrap().len()
}

#[test]
fn pragma_update_sets_the_pragma_value() {
    let connection = open_memory();
    connection.pragma_update("user_version", "7").unwrap();
    assert_eq!(single_integer(&*connection, "PRAGMA user_version"), 7);
}

#[test]
fn zero_busy_timeout_reports_busy_without_waiting_for_the_lock_holder() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("busy.db");
    let connection = SqliteDriver.open(&path, OpenOptions::default()).unwrap();
    connection
        .execute_batch("CREATE TABLE items(value INTEGER)")
        .unwrap();
    connection.busy_timeout(Duration::ZERO).unwrap();

    let blocker = rusqlite::Connection::open(&path).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    // The default busy timeout (5 s) would wait for this release and succeed.
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        blocker.execute_batch("COMMIT").unwrap();
    });

    let result = connection.begin();
    release.join().unwrap();
    assert_eq!(outcome(result), "Busy(\"writer busy\")");
}

#[test]
fn commit_constraint_failure_is_reported_and_keeps_the_connection_open() {
    let connection = open_memory();
    connection
        .execute_batch(
            "CREATE TABLE parent(id INTEGER PRIMARY KEY);
             CREATE TABLE child(parent_id INTEGER
                 REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)",
        )
        .unwrap();
    connection.begin().unwrap();
    connection
        .execute(
            "INSERT INTO child(parent_id) VALUES (?1)",
            Params(vec![Value::Integer(5)]),
        )
        .unwrap();

    assert_eq!(
        outcome(connection.commit()),
        "Constraint(\"constraint failed\")"
    );
    connection.rollback().unwrap();
    assert_eq!(
        single_integer(&*connection, "SELECT count(*) FROM child"),
        0
    );
}

#[test]
fn commit_error_without_a_classification_is_commit_unknown_and_closes_the_connection() {
    let connection = open_memory();
    // COMMIT without an open transaction fails with SQLITE_ERROR.
    assert_eq!(outcome(connection.commit()), "CommitUnknown");
    assert_eq!(outcome(connection.execute_batch("SELECT 1")), "Closed");
}

#[test]
fn unique_and_primary_key_violations_keep_their_category() {
    let connection = open_memory();
    connection
        .execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT UNIQUE)")
        .unwrap();
    let insert = |id: i64, name: &str| {
        connection.execute(
            "INSERT INTO items(id, name) VALUES (?1, ?2)",
            Params(vec![Value::Integer(id), Value::Text(name.into())]),
        )
    };
    insert(1, "a").unwrap();
    assert_eq!(
        outcome(insert(2, "a")),
        "Constraint(\"UNIQUE constraint failed\")"
    );
    assert_eq!(
        outcome(insert(1, "b")),
        "Constraint(\"PRIMARY KEY constraint failed\")"
    );
}

#[test]
fn checkpoint_truncates_the_wal_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("checkpoint.db");
    let connection = SqliteDriver.open(&path, OpenOptions::default()).unwrap();
    connection
        .execute_batch("CREATE TABLE items(value INTEGER); INSERT INTO items VALUES (1)")
        .unwrap();
    assert!(wal_size(&path) > 0);

    connection.checkpoint().unwrap();

    assert_eq!(wal_size(&path), 0);
}

#[test]
fn checkpoint_blocked_by_a_reader_is_busy() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("reader.db");
    let connection = SqliteDriver.open(&path, OpenOptions::default()).unwrap();
    connection
        .execute_batch("CREATE TABLE items(value INTEGER); INSERT INTO items VALUES (1)")
        .unwrap();
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT count(*) FROM items", [], |row| row.get(0))
        .unwrap();
    connection
        .execute_batch("INSERT INTO items VALUES (2)")
        .unwrap();
    connection.busy_timeout(Duration::ZERO).unwrap();

    let result = connection.checkpoint();
    reader.execute_batch("COMMIT").unwrap();
    assert_eq!(outcome(result), "Busy(\"checkpoint could not finish\")");
}

fn mapped(error: rusqlite::Error) -> String {
    format!("{:?}", map_error_ref(&error))
}

fn sqlite_failure(extended_code: i32) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(extended_code), None)
}

#[test]
fn map_error_ref_maps_rusqlite_errors_to_storage_categories() {
    use rusqlite::types::Type;
    let bytes = vec![0x66, 0xff];
    let invalid_utf8 = std::str::from_utf8(&bytes).unwrap_err();
    let cases = [
        (rusqlite::Error::QueryReturnedNoRows, "QueryReturnedNoRows"),
        (
            rusqlite::Error::FromSqlConversionFailure(0, Type::Text, "synthetic".into()),
            "ConversionFailure(\"column conversion failed\")",
        ),
        (
            rusqlite::Error::InvalidColumnType(0, "value".into(), Type::Blob),
            "ConversionFailure(\"column conversion failed\")",
        ),
        (
            rusqlite::Error::IntegralValueOutOfRange(0, 300),
            "ConversionFailure(\"column conversion failed\")",
        ),
        (
            rusqlite::Error::Utf8Error(0, invalid_utf8),
            "ConversionFailure(\"column conversion failed\")",
        ),
        (
            rusqlite::Error::ToSqlConversionFailure("synthetic".into()),
            "ToSqlConversionFailure(\"invalid SQL parameter\")",
        ),
        // SQLITE_BUSY and SQLITE_BUSY_SNAPSHOT.
        (sqlite_failure(5), "Busy(\"writer busy\")"),
        (
            sqlite_failure(BUSY_SNAPSHOT),
            "BusySnapshot(\"snapshot busy\")",
        ),
        // SQLITE_BUSY_RECOVERY has the busy primary code but is not a snapshot.
        (sqlite_failure(261), "Busy(\"writer busy\")"),
        // SQLITE_MISUSE, SQLITE_CORRUPT and SQLITE_NOTADB.
        (
            sqlite_failure(21),
            "Misuse(\"invalid connection operation\")",
        ),
        (sqlite_failure(11), "Corrupt(\"corrupt database\")"),
        (sqlite_failure(26), "NotAdb(\"invalid database\")"),
        (
            sqlite_failure(CONSTRAINT_UNIQUE),
            "Constraint(\"UNIQUE constraint failed\")",
        ),
        (
            sqlite_failure(CONSTRAINT_PRIMARYKEY),
            "Constraint(\"PRIMARY KEY constraint failed\")",
        ),
        // SQLITE_CONSTRAINT_NOTNULL.
        (sqlite_failure(1299), "Constraint(\"constraint failed\")"),
        // SQLITE_CANTOPEN.
        (sqlite_failure(14), "Unavailable"),
        (rusqlite::Error::InvalidQuery, "Unavailable"),
    ];
    for (error, expected) in cases {
        let description = format!("{error:?}");
        assert_eq!(mapped(error), expected, "{description}");
    }
}
