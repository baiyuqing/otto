//! Session file decoding at its limits: the session id rules checked before
//! a file is created, the file size cap, and the window
//! `final_pi_record_state` searches for the start of an unterminated final
//! record.

use super::*;
use crate::store::with_session_file_cap_for_test;
use otto_transcript::MAX_SESSION_ENTRY_BYTES;

/// The file cap the boundary test enforces through
/// `with_session_file_cap_for_test`, in place of the 256 MiB
/// `MAX_SESSION_FILE_BYTES`; small enough to fill with a few records.
const TEST_FILE_CAP: usize = 64 << 10;

#[test]
fn session_ids_that_are_path_elements_or_contain_separators_are_rejected() {
    let temp = TempDir::new();
    let workspace = temp.join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    for id in [".", "..", "a/b", "a\\b", "\\", " "] {
        let mut header = test_header(&workspace);
        header.id = id.into();
        let error = Store::create(temp.join("root"), header)
            .map(|_| ())
            .expect_err(id);
        assert_eq!(error.kind(), PiErrorKind::Invalid, "{id}");
        assert!(
            error.to_string().contains("session id is invalid"),
            "{id}: {error}"
        );
    }
    assert!(!temp.join("root").exists());
}

/// A closed session with one message. Returns its path and the id of its
/// last entry.
fn closed_session(temp: &TempDir) -> (String, String) {
    let (store, _) = new_store(temp);
    store.append_message(&user("hello")).expect("append");
    let path = store.path();
    store.close().expect("close");
    let last = json_lines(Path::new(&path))
        .last()
        .and_then(|line| line["id"].as_str().map(str::to_owned))
        .expect("last entry id");
    (path, last)
}

/// A custom entry record of exactly `length` bytes, its newline included.
fn padded_custom_record(id: &str, parent: &str, length: usize) -> Vec<u8> {
    let mut record = format!(
        r#"{{"type":"custom","id":"{id}","parentId":"{parent}","timestamp":"2026-08-27T12:00:00Z","customType":"test.pad","data":{{}}"#
    )
    .into_bytes();
    assert!(
        record.len() + 2 <= length,
        "record of {length} bytes is too short"
    );
    record.resize(length - 2, b' ');
    record.extend_from_slice(b"}\n");
    record
}

/// Appends custom entries until the file is exactly `cap` bytes long, each
/// record no larger than `MAX_SESSION_ENTRY_BYTES`.
fn pad_to_file_cap(path: &str, mut parent: String, cap: usize) {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open for append");
    let mut size = fs::metadata(path).expect("stat").len() as usize;
    let mut number = 0u32;
    while size < cap {
        let remaining = cap - size;
        // A full record is MAX_SESSION_ENTRY_BYTES plus its newline. Leave at
        // least 4096 bytes for the last record so it can hold its fields.
        let length = if remaining > MAX_SESSION_ENTRY_BYTES + 1 + 4096 {
            MAX_SESSION_ENTRY_BYTES + 1
        } else if remaining > MAX_SESSION_ENTRY_BYTES + 1 {
            remaining / 2
        } else {
            remaining
        };
        let id = format!("{:08x}", 0x1000_0000 + number);
        file.write_all(&padded_custom_record(&id, &parent, length))
            .expect("append padding record");
        parent = id;
        number += 1;
        size += length;
    }
    file.sync_all().expect("sync");
    assert_eq!(fs::metadata(path).expect("stat").len(), cap as u64);
}

#[test]
fn a_file_of_exactly_the_cap_is_read_and_one_over_it_is_not_repaired() {
    let temp = TempDir::new();
    let (path, last) = closed_session(&temp);
    pad_to_file_cap(&path, last, TEST_FILE_CAP);
    with_session_file_cap_for_test(TEST_FILE_CAP, || {
        let messages = Store::read_transcript(&path).expect("a file at the cap is read");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text(), "hello");

        // An unterminated final record past the cap. Open repair would drop
        // it and leave a file at the cap; the size check rejects the file
        // first and names the cap it enforced.
        open_repair::append_raw(&path, br#"{"type":"cus"#);
        let size = fs::metadata(&path).expect("stat").len();
        let error = Store::open(&path).map(|_| ()).expect_err("over the cap");
        assert_eq!(error.kind(), PiErrorKind::FileTooLarge, "{error}");
        assert!(
            error.to_string().contains(&TEST_FILE_CAP.to_string()),
            "{error}"
        );
        let error = Store::read_transcript(&path).expect_err("over the cap");
        assert_eq!(error.kind(), PiErrorKind::FileTooLarge, "{error}");
        assert_eq!(fs::metadata(&path).expect("stat").len(), size);
    });
}

/// Outside `with_session_file_cap_for_test` the check enforces the real
/// 256 MiB cap: the same over-cap file of the test above opens.
#[test]
fn the_test_cap_applies_only_inside_its_scope() {
    let temp = TempDir::new();
    let (path, last) = closed_session(&temp);
    pad_to_file_cap(&path, last, TEST_FILE_CAP);
    with_session_file_cap_for_test(TEST_FILE_CAP / 2, || {
        let error = Store::read_transcript(&path).expect_err("over the lowered cap");
        assert_eq!(error.kind(), PiErrorKind::FileTooLarge, "{error}");
    });
    let messages = Store::read_transcript(&path).expect("under the real cap");
    assert_eq!(messages.len(), 1);
}

#[test]
fn an_unterminated_final_record_of_the_entry_limit_is_truncated_on_open() {
    let temp = TempDir::new();
    let (path, _) = closed_session(&temp);
    let before = fs::read(&path).expect("read");
    let mut record = br#"{"type":"custom","data":"#.to_vec();
    record.resize(MAX_SESSION_ENTRY_BYTES, b' ');
    open_repair::append_raw(&path, &record);

    let (store, warnings) = Store::open(&path).expect("open repairs the file");
    assert!(
        warnings.iter().any(|warning| warning
            .message
            .contains("truncated incomplete final session line")),
        "{warnings:?}"
    );
    store.close().expect("close");
    assert_eq!(fs::read(&path).expect("read"), before);
}

#[test]
fn an_unterminated_final_record_over_the_entry_limit_is_rejected_for_its_size() {
    let temp = TempDir::new();
    let (path, _) = closed_session(&temp);
    let mut record = br#"{"type":"custom","data":"#.to_vec();
    record.resize(record.len() + MAX_SESSION_ENTRY_BYTES + 1, b' ');
    open_repair::append_raw(&path, &record);
    let size = fs::metadata(&path).expect("stat").len();

    let error = Store::read_transcript(&path).expect_err("record over the limit");
    assert_eq!(error.kind(), PiErrorKind::EntryTooLarge, "{error}");
    let error = Store::open(&path)
        .map(|_| ())
        .expect_err("record over the limit");
    assert_eq!(error.kind(), PiErrorKind::EntryTooLarge, "{error}");
    assert_eq!(fs::metadata(&path).expect("stat").len(), size);
}

#[test]
fn a_file_that_is_one_unterminated_header_reports_the_header_error() {
    let temp = TempDir::new();
    let path = temp.join("partial.jsonl");
    fs::write(&path, br#"{"type":"session","version":3,"id":"x"#).expect("write");
    let error = Store::read_transcript(&path).expect_err("no complete record");
    assert!(error.to_string().contains("session line 1"), "{error}");
}
