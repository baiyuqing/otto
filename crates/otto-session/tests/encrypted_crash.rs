//! Process-exit boundaries for the draft journal, not simulated power loss.
#![cfg(feature = "draft-encrypted-sessions")]

use std::fs;
use std::sync::Arc;

use otto_faults::crash::{self, Role};
use otto_faults::files::{FaultyFileDriver, FileOp};
use otto_faults::{Fault, FaultPlan, Rule, Trigger};
use otto_platform::fsops::PosixDriver;
use otto_platform::fsops::files::FileDriver;
use otto_session::encrypted::SessionKey;
use otto_session::encrypted::journal::{Journal, JournalError};

const ID: &str = "22000000000000000000000000000001";
const WORKSPACE: &str = "test-encrypted-workspace";
const ACKED: &[u8] = b"synthetic previously acknowledged record";
const IN_FLIGHT: &[u8] = b"synthetic in-flight record for crash test";

#[derive(Clone, Copy)]
enum Publication {
    BeforeLink,
    AfterLinkBeforeDirectorySync,
}

fn run_creation_exit(name: String, boundary: Publication) {
    crash::run(name, |role| {
        let key = SessionKey::from_slice(&[33; 32]).unwrap();
        match role {
            Role::Child(dir) => {
                let op = match boundary {
                    Publication::BeforeLink => FileOp::PublishJournal,
                    Publication::AfterLinkBeforeDirectorySync => FileOp::RootSync,
                };
                let plan = FaultPlan::new(vec![Rule::new(op, Trigger::Nth(1), Fault::Exit)]);
                let driver = FaultyFileDriver::new(Arc::new(PosixDriver), plan);
                let root = driver.open_root(dir).unwrap();
                let _writer = Journal::create(&*root, ID, WORKSPACE, &key).unwrap();
                panic!("fault did not stop creation");
            }
            Role::Parent(dir, status) => {
                assert_eq!(status.code(), Some(crash::CRASH_EXIT));
                let root = PosixDriver.open_root(dir).unwrap();
                let path = dir.join(format!("{ID}.ottoenc"));
                match boundary {
                    Publication::BeforeLink => {
                        assert!(!path.try_exists().unwrap());
                        assert!(matches!(
                            Journal::open(&*root, ID, WORKSPACE, &key),
                            Err(JournalError::Access(std::io::ErrorKind::NotFound))
                        ));
                        assert!(!path.try_exists().unwrap(), "open must not adopt an orphan");
                    }
                    Publication::AfterLinkBeforeDirectorySync => {
                        // Process exit, not simulated power failure: the link remains visible.
                        let before = fs::read(&path).unwrap();
                        let (_writer, rows) = Journal::open(&*root, ID, WORKSPACE, &key).unwrap();
                        assert!(rows.is_empty());
                        assert_eq!(fs::read(path).unwrap(), before);
                    }
                }
            }
        }
    });
}

#[test]
fn exit_before_publish_does_not_turn_a_temp_file_into_a_session() {
    run_creation_exit(crash::name_of(&|| {}), Publication::BeforeLink);
}

#[test]
fn exit_after_publish_before_directory_sync_reopens_only_authenticated_header() {
    run_creation_exit(
        crash::name_of(&|| {}),
        Publication::AfterLinkBeforeDirectorySync,
    );
}

enum Recovered {
    Incomplete,
    Complete,
}

fn run_exit_test(name: String, op: FileOp, fault: Fault, expected: Recovered) {
    crash::run(name, |role| {
        let key = SessionKey::from_slice(&[33; 32]).unwrap();
        match role {
            Role::Child(dir) => {
                // The header and first append succeed. Exit DURING the second append.
                let plan = FaultPlan::new(vec![Rule::new(op, Trigger::Nth(3), fault)]);
                let driver = FaultyFileDriver::new(Arc::new(PosixDriver), plan);
                let root = driver.open_root(dir).unwrap();
                let mut journal = Journal::create(&*root, ID, WORKSPACE, &key).unwrap();
                journal.append_redacted(ACKED).unwrap();
                journal.append_redacted(IN_FLIGHT).unwrap();
                panic!("fault did not stop the writer");
            }
            Role::Parent(dir, status) => {
                assert_eq!(status.code(), Some(crash::CRASH_EXIT));
                let path = dir.join(format!("{ID}.ottoenc"));
                let before = fs::read(&path).unwrap();
                let root = PosixDriver.open_root(dir).unwrap();
                match expected {
                    Recovered::Incomplete => assert!(matches!(
                        Journal::open(&*root, ID, WORKSPACE, &key),
                        Err(JournalError::Incomplete)
                    )),
                    Recovered::Complete => {
                        let (_writer, rows) = Journal::open(&*root, ID, WORKSPACE, &key).unwrap();
                        assert_eq!(rows.len(), 2, "missing or replayed record");
                        assert_eq!(rows[0].as_bytes(), ACKED);
                        assert_eq!(rows[1].as_bytes(), IN_FLIGHT);
                    }
                }
                assert_eq!(
                    fs::read(path).unwrap(),
                    before,
                    "opening must not replay or repair"
                );
                for entry in fs::read_dir(dir).unwrap() {
                    let bytes = fs::read(entry.unwrap().path()).unwrap();
                    for marker in [ACKED, IN_FLIGHT] {
                        assert!(!bytes.windows(marker.len()).any(|part| part == marker));
                    }
                }
            }
        }
    });
}

#[test]
fn exit_after_one_ciphertext_byte_preserves_tail_without_reopening_for_append() {
    run_exit_test(
        crash::name_of(&|| {}),
        FileOp::Write,
        Fault::ShortExit { keep: 1 },
        Recovered::Incomplete,
    );
}

#[test]
fn exit_after_sync_before_ack_recovers_record_once() {
    run_exit_test(
        crash::name_of(&|| {}),
        FileOp::FileSync,
        Fault::ExitAfter,
        Recovered::Complete,
    );
}
