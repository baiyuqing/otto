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
fn repeat_create_of_published_id_does_not_allocate_new_orphans() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let key = key();
    let mut journal = Journal::create(&*root, ID, WS, &key).unwrap();
    journal.append_redacted(TEXT).unwrap();
    let original = fs::read(tmp.path().join(format!("{ID}.ottoenc"))).unwrap();
    for _ in 0..16 {
        assert!(matches!(
            Journal::create(&*root, ID, WS, &key),
            Err(JournalError::Access(std::io::ErrorKind::AlreadyExists))
        ));
    }
    assert_eq!(
        fs::read_dir(tmp.path()).unwrap().count(),
        1,
        "duplicate create must not accumulate temporary files"
    );
    assert_eq!(
        fs::read(tmp.path().join(format!("{ID}.ottoenc"))).unwrap(),
        original
    );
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

// Deliberately synthetic input; never use a real passphrase in a test.
const TEST_PASSPHRASE: &[u8] = b"synthetic journal test input";
const PASSPHRASE_MARKER: &[u8] = b"OTTOENC-DRAFT\0\x02\0";

#[test]
fn passphrase_journal_reopens_under_lock_and_keeps_transcript_off_disk() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let mut journal = Journal::create_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE).unwrap();
    journal.append_redacted(TEXT).unwrap();
    assert!(Journal::open_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE).is_err());
    drop(journal);

    let (mut journal, records) =
        Journal::open_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].as_bytes(), TEXT);
    journal.append_redacted(b"a synthetic reply").unwrap();
    drop(journal);

    let (_journal, records) =
        Journal::open_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].as_bytes(), b"a synthetic reply");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    let disk = fs::read(tmp.path().join(format!("{ID}.jsonl.ottoenc"))).unwrap();
    assert!(disk.starts_with(PASSPHRASE_MARKER));
    for secret in [TEST_PASSPHRASE, TEXT, records[1].as_bytes()] {
        assert!(!disk.windows(secret.len()).any(|bytes| bytes == secret));
    }
}

#[test]
fn passphrase_journal_rejects_wrong_passphrase_and_mutated_salt() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let mut journal = Journal::create_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE).unwrap();
    journal.append_redacted(TEXT).unwrap();
    drop(journal);

    let path = tmp.path().join(format!("{ID}.jsonl.ottoenc"));
    let original = fs::read(&path).unwrap();
    assert!(matches!(
        Journal::open_with_passphrase(&*root, ID, WS, b"different synthetic input"),
        Err(JournalError::Codec(CodecError::Invalid))
    ));
    assert_eq!(fs::read(&path).unwrap(), original);

    // Re-creating in a separate root with the same identity and passphrase
    // must choose a fresh 16-byte salt, not one derived from that identity.
    let other = tempdir().unwrap();
    let other_root = PosixDriver.open_root(other.path()).unwrap();
    let _other = Journal::create_with_passphrase(&*other_root, ID, WS, TEST_PASSPHRASE).unwrap();
    let other_bytes = fs::read(other.path().join(format!("{ID}.jsonl.ottoenc"))).unwrap();
    let salt = PASSPHRASE_MARKER.len()..PASSPHRASE_MARKER.len() + 16;
    assert_ne!(original[salt.clone()], other_bytes[salt.clone()]);

    let mut tampered = original;
    tampered[salt.start] ^= 1;
    fs::write(&path, &tampered).unwrap();
    assert!(matches!(
        Journal::open_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE),
        Err(JournalError::Codec(CodecError::Invalid))
    ));
    assert_eq!(fs::read(&path).unwrap(), tampered);
}

#[test]
fn passphrase_open_never_falls_back_to_plaintext_or_raw_key() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let key = key();
    let raw = Journal::create(&*root, ID, WS, &key).unwrap();
    drop(raw);
    let plaintext = tmp.path().join(format!("{ID}.jsonl"));
    fs::write(&plaintext, TEXT).unwrap();
    assert!(matches!(
        Journal::open_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE),
        Err(JournalError::Access(std::io::ErrorKind::NotFound))
    ));

    let encrypted = tmp.path().join(format!("{ID}.jsonl.ottoenc"));
    for incompatible in [
        TEXT.to_vec(),
        fs::read(tmp.path().join(format!("{ID}.ottoenc"))).unwrap(),
    ] {
        fs::write(&encrypted, &incompatible).unwrap();
        assert!(matches!(
            Journal::open_with_passphrase(&*root, ID, WS, TEST_PASSPHRASE),
            Err(JournalError::Codec(CodecError::Invalid))
        ));
        assert_eq!(fs::read(&encrypted).unwrap(), incompatible);
    }
    assert_eq!(fs::read(plaintext).unwrap(), TEXT);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 3);
}

#[test]
fn invalid_passphrase_create_does_not_publish_or_leave_a_temporary() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    for invalid in [&[][..], &[b'x'; 1025]] {
        assert!(matches!(
            Journal::create_with_passphrase(&*root, ID, WS, invalid),
            Err(JournalError::Codec(CodecError::InvalidPassphrase))
        ));
    }
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

// A published link can exist even though create could not acknowledge its
// directory sync. Reopen must sync the authenticated header's file AND link.
#[test]
fn reopen_published_header_requires_both_syncs() {
    for reopen_fault in [FileOp::FileSync, FileOp::RootSync] {
        let tmp = tempdir().unwrap();
        let plan = FaultPlan::new(vec![
            Rule::new(
                FileOp::RootSync,
                Trigger::Nth(1),
                Fault::Before(FaultError::Os(libc::EIO)),
            ),
            Rule::new(
                reopen_fault,
                Trigger::Nth(2),
                Fault::Before(FaultError::Os(libc::EIO)),
            ),
        ]);
        let driver = FaultyFileDriver::new(Arc::new(PosixDriver), plan.clone());
        let root = driver.open_root(tmp.path()).unwrap();
        let key = key();
        assert!(matches!(
            Journal::create(&*root, ID, WS, &key),
            Err(JournalError::CommitUnknown)
        ));
        let path = tmp.path().join(format!("{ID}.ottoenc"));
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            Journal::open(&*root, ID, WS, &key),
            Err(JournalError::CommitUnknown)
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
        plan.assert_all_fired();
        let clean = PosixDriver.open_root(tmp.path()).unwrap();
        let (writer, rows) = Journal::open(&*clean, ID, WS, &key).unwrap();
        assert!(rows.is_empty());
        drop(writer);
    }
}

// A complete frame whose append sync failed is visible after process exit,
// but it must not be returned as authenticated history until BOTH reopen
// durability barriers succeed. Nth counts include create and append.
#[test]
fn reopen_unsynced_complete_frame_requires_both_syncs() {
    for reopen_fault in [FileOp::FileSync, FileOp::RootSync] {
        let tmp = tempdir().unwrap();
        let reopen_nth = if reopen_fault == FileOp::FileSync {
            3
        } else {
            2
        };
        let plan = FaultPlan::new(vec![
            Rule::new(
                FileOp::FileSync,
                Trigger::Nth(2),
                Fault::Before(FaultError::Os(libc::EIO)),
            ),
            Rule::new(
                reopen_fault,
                Trigger::Nth(reopen_nth),
                Fault::Before(FaultError::Os(libc::EIO)),
            ),
        ]);
        let driver = FaultyFileDriver::new(Arc::new(PosixDriver), plan.clone());
        let root = driver.open_root(tmp.path()).unwrap();
        let key = key();
        let mut writer = Journal::create(&*root, ID, WS, &key).unwrap();
        assert!(matches!(
            writer.append_redacted(TEXT),
            Err(JournalError::CommitUnknown)
        ));
        drop(writer);
        let path = tmp.path().join(format!("{ID}.ottoenc"));
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            Journal::open(&*root, ID, WS, &key),
            Err(JournalError::CommitUnknown)
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
        plan.assert_all_fired();
        let clean = PosixDriver.open_root(tmp.path()).unwrap();
        let (writer, rows) = Journal::open(&*clean, ID, WS, &key).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].as_bytes(), TEXT);
        drop(writer);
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
fn enospc_before_write_and_short_write_poison_handle_without_replay() {
    for fault in [
        Fault::Before(FaultError::Os(libc::ENOSPC)),
        Fault::Short {
            keep: 3,
            error: FaultError::Os(libc::ENOSPC),
        },
    ] {
        let tmp = tempdir().unwrap();
        // First write creates the header; the second targets the first append.
        let plan = FaultPlan::new(vec![Rule::new(FileOp::Write, Trigger::Nth(2), fault)]);
        let driver = FaultyFileDriver::new(Arc::new(PosixDriver), plan.clone());
        let root = driver.open_root(tmp.path()).unwrap();
        let key = key();
        let mut journal = Journal::create(&*root, ID, WS, &key).unwrap();
        let before = journal.writer.committed_bytes();
        assert!(matches!(
            journal.append_redacted(TEXT),
            Err(JournalError::CommitUnknown)
        ));
        assert_eq!(journal.writer.committed_bytes(), before);
        assert_eq!(journal.permission, AppendPermission::Poisoned);
        let path = tmp.path().join(format!("{ID}.ottoenc"));
        let snapshot = fs::read(&path).unwrap();
        assert!(matches!(
            journal.append_redacted(b"never replay"),
            Err(JournalError::CommitUnknown)
        ));
        assert_eq!(fs::read(&path).unwrap(), snapshot);
        drop(journal);
        // A short final frame cannot be silently repaired, even on reopen.
        if snapshot.len() > before {
            assert!(matches!(
                Journal::open(&*root, ID, WS, &key),
                Err(JournalError::Incomplete)
            ));
        } else {
            let (journal, rows) = Journal::open(&*root, ID, WS, &key).unwrap();
            assert!(rows.is_empty());
            drop(journal);
        }
        plan.assert_all_fired();
    }
}

#[test]
fn pre_io_limit_rejection_remains_retryable_and_advances_only_on_commit() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let key = key();
    let mut journal = Journal::create(&*root, ID, WS, &key).unwrap();
    let before = journal.writer.committed_bytes();
    assert!(matches!(
        journal.append_redacted(&vec![0; super::super::MAX_RECORD_BYTES + 1]),
        Err(JournalError::Codec(CodecError::LimitExceeded))
    ));
    assert_eq!(journal.writer.committed_bytes(), before);
    assert_eq!(
        journal.permission,
        AppendPermission::Ready {
            committed_len: before
        }
    );
    journal.append_redacted(TEXT).unwrap();
    assert_eq!(journal.writer.committed_records(), 1);
    drop(journal);
    let (_journal, rows) = Journal::open(&*root, ID, WS, &key).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].as_bytes(), TEXT);
}

#[test]
fn container_size_rejection_preserves_append_permission() {
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let key = key();
    let mut journal = Journal::create(&*root, ID, WS, &key).unwrap();
    let large = vec![0; super::super::MAX_RECORD_BYTES];
    for _ in 0..15 {
        journal.append_redacted(&large).unwrap();
    }
    let before = journal.writer.committed_bytes();
    assert!(matches!(
        journal.append_redacted(&large),
        Err(JournalError::Codec(CodecError::LimitExceeded))
    ));
    assert_eq!(journal.writer.committed_bytes(), before);
    assert_eq!(
        journal.permission,
        AppendPermission::Ready {
            committed_len: before
        }
    );
    journal.append_redacted(TEXT).unwrap();
    assert_eq!(journal.writer.committed_records(), 16);
    drop(journal);
    let (_journal, rows) = Journal::open(&*root, ID, WS, &key).unwrap();
    assert_eq!(rows.len(), 16);
    assert_eq!(rows[15].as_bytes(), TEXT);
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

#[test]
fn child_journal_is_keyed_from_its_parent_and_bound_to_its_name() {
    const CHILD_ID: &str = "00000000000000000000000000000002";
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let keys = PassphraseKeys::new(Zeroizing::new(TEST_PASSPHRASE.to_vec())).unwrap();
    let parent = Journal::create_session(&*root, ID, WS, &keys, &[]).unwrap();
    let stem = format!("t1-{CHILD_ID}");
    let mut child = Journal::create_child(
        &*root,
        &stem,
        WS,
        &keys,
        &*root,
        &format!("{ID}{PASSPHRASE_SUFFIX}"),
        &[],
    )
    .unwrap();
    child.append_redacted(TEXT).unwrap();
    drop(child);
    assert_eq!(keys.derivations(), 1, "the child reuses the parent's key");

    let name = format!("{stem}{PASSPHRASE_SUFFIX}");
    let bytes = fs::read(tmp.path().join(&name)).unwrap();
    assert!(!bytes.windows(TEXT.len()).any(|window| window == TEXT));
    let Opened::Complete(_, records) =
        Journal::open_with_keys(&*root, &stem, WS, &keys, &|_, _| true).unwrap()
    else {
        panic!("expected a complete child journal");
    };
    assert_eq!(records[0].as_bytes(), TEXT);
    // Another passphrase derives another parent key.
    let other = PassphraseKeys::new(Zeroizing::new(b"another passphrase".to_vec())).unwrap();
    assert!(decode_passphrase_bytes(&bytes, &stem, WS, &other).is_err());
    // A child container never opens as a session, under another task or ID,
    // or with a substituted salt.
    fs::write(
        tmp.path().join(format!("{CHILD_ID}{PASSPHRASE_SUFFIX}")),
        &bytes,
    )
    .unwrap();
    assert!(Journal::open_with_keys(&*root, CHILD_ID, WS, &keys, &|_, _| true).is_err());
    assert!(decode_passphrase_bytes(&bytes, &format!("t2-{CHILD_ID}"), WS, &keys).is_ok());
    assert!(decode_passphrase_bytes(&bytes, &format!("t1-{ID}"), WS, &keys).is_err());
    let mut salted = bytes.clone();
    salted[16] ^= 1;
    assert!(decode_passphrase_bytes(&salted, &stem, WS, &keys).is_err());
    // A child cannot be keyed from another child.
    assert!(
        Journal::create_child(
            &*root,
            "t3-00000000000000000000000000000003",
            WS,
            &keys,
            &*root,
            &name,
            &[]
        )
        .is_err()
    );
    drop(parent);
}

#[test]
fn a_torn_passphrase_journal_saves_its_suffix_and_appends_after_the_prefix() {
    const A: &[u8] = b"synthetic record a";
    const B: &[u8] = b"synthetic record b";
    const C: &[u8] = b"synthetic record c";
    let tmp = tempdir().unwrap();
    let root = PosixDriver.open_root(tmp.path()).unwrap();
    let keys = PassphraseKeys::new(Zeroizing::new(TEST_PASSPHRASE.to_vec())).unwrap();
    let path = tmp.path().join(format!("{ID}{PASSPHRASE_SUFFIX}"));
    let torn_path = tmp.path().join(format!("{ID}{PASSPHRASE_SUFFIX}.torn"));
    let len = || fs::metadata(&path).unwrap().len() as usize;
    let mut journal = Journal::create_session(&*root, ID, WS, &keys, &[A.to_vec()]).unwrap();
    let at_b = len();
    journal.append_redacted(B).unwrap();
    let at_c = len();
    journal.append_redacted(C).unwrap();
    drop(journal);
    let full = fs::read(&path).unwrap();
    let cut = full.len() - 3;

    // An append cut short. Reading leaves its frame out; opening writes
    // nothing until the suffix is saved and removed.
    fs::write(&path, &full[..cut]).unwrap();
    assert_eq!(
        Journal::read_with_keys(&*root, ID, WS, &keys)
            .unwrap()
            .len(),
        2
    );
    let Opened::TornTail(torn) =
        Journal::open_with_keys(&*root, ID, WS, &keys, &|_, _| true).unwrap()
    else {
        panic!("expected a torn tail");
    };
    assert_eq!(torn.records().len(), 2);
    assert_eq!(len(), cut);
    assert!(!torn_path.exists());
    let (mut journal, rows, saved) = torn.discard_tail(&*root).unwrap();
    assert_eq!(rows[1].as_bytes(), B);
    assert_eq!(tmp.path().join(saved), torn_path);
    assert_eq!(fs::read(&torn_path).unwrap(), &full[at_c..cut]);
    assert_eq!(fs::read(&path).unwrap(), &full[..at_c]);
    journal.append_redacted(C).unwrap();
    drop(journal);
    let Opened::Complete(_, rows) =
        Journal::open_with_keys(&*root, ID, WS, &keys, &|_, _| true).unwrap()
    else {
        panic!("expected a complete journal after the append");
    };
    let rows: Vec<&[u8]> = rows.iter().map(PlaintextRecord::as_bytes).collect();
    assert_eq!(rows, [A, B, C]);

    // A damaged length field of B hides the intact C. Both frames are
    // appended to the same `.torn` file before the journal is truncated.
    let full = fs::read(&path).unwrap();
    let mut damaged = full.clone();
    let claimed = u32::try_from(full.len() - at_b).unwrap();
    let length = super::super::framing::LENGTH;
    damaged[at_b + length.start..at_b + length.end].copy_from_slice(&claimed.to_be_bytes());
    fs::write(&path, &damaged).unwrap();
    let saved_before = fs::read(&torn_path).unwrap();
    let Opened::TornTail(torn) =
        Journal::open_with_keys(&*root, ID, WS, &keys, &|_, _| true).unwrap()
    else {
        panic!("expected a torn tail");
    };
    let (journal, rows, _) = torn.discard_tail(&*root).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        fs::read(&torn_path).unwrap(),
        [saved_before.as_slice(), &damaged[at_b..]].concat()
    );
    assert_eq!(fs::read(&path).unwrap(), &full[..at_b]);
    drop(journal);
}
