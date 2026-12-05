use super::*;
use otto_faults::files::{FaultyFileDriver, FileOp};
use otto_faults::{Fault, FaultError, FaultPlan, Rule, Trigger};
use otto_platform::fsops::PosixDriver;
use otto_platform::fsops::files::FileDriver;
use std::fs;
use std::sync::Arc;
use tempfile::tempdir;

const ID: &str = "00000000000000000000000000000001";
const WS: &str = "01010101010101010101010101010101";
const TEXT: &[u8] = b"synthetic unannounced moon orchard idea";
fn key() -> SessionKey {
    SessionKey::from_slice(&[19; 32]).unwrap()
}

#[test]
fn durable_records_reopen_and_append_without_plaintext_files() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let key = key();
    let mut first = Journal::create(&*root, ID, WS, &key).unwrap();
    first.append_redacted(TEXT).unwrap();
    assert!(
        Journal::open(&*root, ID, WS, &key).is_err(),
        "lock must exclude a second writer"
    );
    assert!(Journal::create(&*root, ID, WS, &key).is_err());
    drop(first);
    let (mut second, records) = Journal::open(&*root, ID, WS, &key).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].as_bytes(), TEXT);
    second.append_redacted(b"the reply").unwrap();
    drop(second);
    let (_third, records) = Journal::open(&*root, ID, WS, &key).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].as_bytes(), b"the reply");
    for entry in fs::read_dir(tmp.path()).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(TEXT.len()).any(|window| window == TEXT));
    }
}

#[test]
fn uncertain_append_stops_writing_until_verified_reopen() {
    let tmp = tempdir().unwrap();
    let plan = FaultPlan::new(vec![Rule::new(
        FileOp::FileSync,
        Trigger::Nth(2),
        Fault::After(FaultError::Os(libc::EIO)),
    )]);
    let driver = FaultyFileDriver::new(Arc::new(PosixDriver), plan.clone());
    let root = driver.open_root(tmp.path()).unwrap();
    let key = key();
    let mut journal = Journal::create(&*root, ID, WS, &key).unwrap();
    assert!(matches!(
        journal.append_redacted(TEXT),
        Err(JournalError::CommitUnknown)
    ));
    let path = tmp.path().join(format!("{ID}.ottoenc"));
    let snapshot = fs::read(&path).unwrap();
    assert!(matches!(
        journal.append_redacted(b"do not replay"),
        Err(JournalError::CommitUnknown)
    ));
    assert_eq!(fs::read(&path).unwrap(), snapshot);
    drop(journal);
    let (_writer, rows) = Journal::open(&*root, ID, WS, &key).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].as_bytes(), TEXT);
    plan.assert_all_fired();
}

#[test]
fn wrong_key_or_torn_tail_never_repairs_or_exposes_history() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let key = key();
    let mut journal = Journal::create(&*root, ID, WS, &key).unwrap();
    journal.append_redacted(TEXT).unwrap();
    drop(journal);
    let path = tmp.path().join(format!("{ID}.ottoenc"));
    let mut bytes = fs::read(&path).unwrap();
    let wrong = SessionKey::from_slice(&[17; 32]).unwrap();
    assert!(Journal::open(&*root, ID, WS, &wrong).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    bytes.pop();
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        Journal::open(&*root, ID, WS, &key),
        Err(JournalError::Incomplete)
    ));
    assert_eq!(fs::read(&path).unwrap(), bytes);
}
