//! `StoreState` under the store lock: the byte count `reserve` checks
//! against the file cap, the usage flag, session directory creation and the
//! anchor rules of a retained-tail checkpoint.

use super::compaction_list::{checkpoint, message_entry_id};
use super::*;
use otto_transcript::MAX_SESSION_FILE_BYTES;

/// A store whose session file does not exist until the first durable write.
fn lazy_store(temp: &TempDir) -> Store {
    let workspace = temp.join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    Store::create_lazy(temp.join("root"), test_header(&workspace)).expect("create lazy store")
}

/// `file_bytes` is the byte count `reserve` adds a new record to before it
/// compares the sum with `MAX_SESSION_FILE_BYTES`; it must equal the length
/// of the file on disk.
fn assert_counted_bytes_match_file(store: &Store) {
    let counted = store.lock().expect("lock").file_bytes;
    let on_disk = fs::metadata(store.path()).expect("stat session file").len();
    assert_eq!(counted, on_disk as i64);
}

#[test]
fn file_creation_counts_the_header_runtime_thinking_and_deferred_records() {
    let temp = TempDir::new();
    let store = lazy_store(&temp);
    store
        .record_thinking_level("high")
        .expect("record thinking");
    store
        .append_custom_entry_when_created("test.deferred", r#"{"n":1}"#)
        .expect("defer custom entry");
    store
        .append_custom_entry_when_created("test.deferred", r#"{"n":2}"#)
        .expect("defer custom entry");
    store
        .lock()
        .expect("lock")
        .ensure_file()
        .expect("create file");

    let types: Vec<String> = json_lines(Path::new(&store.path()))
        .iter()
        .map(|line| {
            let custom = line["customType"].as_str().unwrap_or_default();
            format!("{}:{custom}", line["type"].as_str().expect("type"))
        })
        .collect();
    assert_eq!(
        types,
        [
            "session:",
            "custom:otto.runtime",
            "thinking_level_change:",
            "custom:test.deferred",
            "custom:test.deferred",
        ]
    );
    assert_counted_bytes_match_file(&store);
    store.close().expect("close");
}

#[test]
fn appends_and_compactions_add_their_record_length_to_the_byte_count() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    assert_counted_bytes_match_file(&store);
    store.append_message(&user("one")).expect("append");
    assert_counted_bytes_match_file(&store);
    store.append_message(&assistant("two")).expect("append");
    let anchor = message_entry_id(&store.path(), 2);
    store
        .append_compaction(&checkpoint(&anchor))
        .expect("append compaction");
    assert_counted_bytes_match_file(&store);
    store.append_message(&user("three")).expect("append");
    assert_counted_bytes_match_file(&store);
    store.close().expect("close");
}

#[test]
fn reserve_accepts_a_record_that_reaches_the_cap_exactly_and_rejects_one_more_byte() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let mut state = store.lock().expect("lock");
    // Ten bytes remain below the cap. A record is its encoding plus the
    // newline delimiter, so nine encoded bytes fill the file to the cap.
    state.file_bytes = MAX_SESSION_FILE_BYTES as i64 - 10;
    assert_eq!(state.reserve(&[b'x'; 9]).expect("fits exactly"), 10);
    let error = state
        .reserve(&[b'x'; 10])
        .expect_err("one byte over the cap");
    assert_eq!(error.kind(), PiErrorKind::FileTooLarge);
    state.file_bytes = 0;
    assert_eq!(state.reserve(&[b'x'; 4]).expect("empty file"), 5);
    drop(state);
    store.close().expect("close");
}

#[test]
fn an_assistant_message_without_usage_does_not_mark_usage_present() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("question")).expect("append");
    store.append_message(&assistant("answer")).expect("append");
    assert_eq!(store.aggregate_usage(), (Usage::default(), false));

    let usage = Usage {
        input_tokens: 7,
        output_tokens: 3,
        ..Usage::default()
    };
    store
        .append_message(&assistant_with_usage("more", usage))
        .expect("append");
    let (aggregate, present) = store.aggregate_usage();
    assert!(present);
    assert_eq!((aggregate.input_tokens, aggregate.output_tokens), (7, 3));
    let path = store.path();
    store.close().expect("close");
    let (reopened, _) = Store::open(&path).expect("open");
    assert_eq!(reopened.aggregate_usage(), (aggregate, true));
    reopened.close().expect("close");
}

#[test]
fn a_session_directory_path_that_is_a_file_fails_with_the_open_error() {
    let temp = TempDir::new();
    let store = lazy_store(&temp);
    let header = store.header();
    let directory =
        list::session_directory(&temp.join("root"), &header.workspace).expect("session directory");
    fs::create_dir_all(directory.parent().expect("root")).expect("create root");
    fs::write(&directory, "not a directory").expect("write file in its place");

    let error = store
        .append_message(&user("hello"))
        .expect_err("no directory");
    assert!(
        error.to_string().contains("open session directory:"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(&directory).expect("file is unchanged"),
        "not a directory"
    );
}

// ---------------------------------------------------------------------------
// compaction anchors
// ---------------------------------------------------------------------------

const TIMESTAMP: &str = "2026-08-27T12:00:00Z";
const TAIL_CHECKPOINT: &str = "0000000c";
const AFTER_MESSAGE: &str = "0000000d";
const AFTER_CUSTOM: &str = "0000000e";

fn line_with_parent(mut line: serde_json::Value, parent: &str) -> String {
    line["parentId"] = serde_json::json!(parent);
    line["timestamp"] = serde_json::json!(TIMESTAMP);
    format!("{line}\n")
}

/// A session whose active path is: runtime, user "one" (U1), a checkpoint
/// anchored at U1 (C0), user "two" (U2), a retained-tail checkpoint without
/// `firstKeptEntryId` (C), user "after" (M) and a custom entry (X). Returns
/// the path and the ids of U1 and U2.
fn retained_tail_session(temp: &TempDir) -> (String, String, String) {
    let (store, _) = new_store(temp);
    store.append_message(&user("one")).expect("append");
    let path = store.path();
    let first = message_entry_id(&path, 1);
    store
        .append_compaction(&checkpoint(&first))
        .expect("append compaction");
    store.append_message(&user("two")).expect("append");
    let second = message_entry_id(&path, 2);
    store.close().expect("close");

    let tail = serde_json::json!({
        "type": "compaction", "id": TAIL_CHECKPOINT, "summary": "tail summary",
        "tokensBefore": 10,
        "retainedTail": [{"role": "user", "content": "kept", "timestamp": 1}],
    });
    let message = serde_json::json!({
        "type": "message", "id": AFTER_MESSAGE,
        "message": {"role": "user", "content": "after", "timestamp": 1},
    });
    let custom = serde_json::json!({
        "type": "custom", "id": AFTER_CUSTOM, "customType": "test.other", "data": {},
    });
    let mut raw = line_with_parent(tail, &second);
    raw.push_str(&line_with_parent(message, TAIL_CHECKPOINT));
    raw.push_str(&line_with_parent(custom, AFTER_MESSAGE));
    open_repair::append_raw(&path, raw.as_bytes());
    (path, first, second)
}

fn anchor_error(store: &Store, anchor: &str) -> String {
    store
        .append_compaction(&checkpoint(anchor))
        .expect_err(anchor)
        .to_string()
}

#[test]
fn a_retained_tail_checkpoint_accepts_only_a_real_entry_after_it() {
    let temp = TempDir::new();
    let (path, first, second) = retained_tail_session(&temp);
    let (store, _) = Store::open(&path).expect("open");
    let active = store.latest_compaction().expect("checkpoint in force");
    assert_eq!(active.id, TAIL_CHECKPOINT);
    assert!(active.retained_tail_only);
    let before = fs::read(&path).expect("read");

    let after = "retained-tail anchor must be a real active-path entry after the checkpoint";
    for anchor in [first.as_str(), second.as_str(), TAIL_CHECKPOINT, "deadbeef"] {
        assert!(anchor_error(&store, anchor).contains(after), "{anchor}");
    }
    assert!(
        anchor_error(&store, AFTER_CUSTOM)
            .contains("retained-tail anchor is not a real context entry")
    );
    assert_eq!(fs::read(&path).expect("read"), before);

    let metadata = store
        .append_compaction(&checkpoint(AFTER_MESSAGE))
        .expect("an anchor after the checkpoint");
    assert_eq!(metadata.first_kept_entry_id, AFTER_MESSAGE);
    assert!(!metadata.retained_tail_only);
    store.close().expect("close");
}

#[test]
fn an_anchor_that_is_not_on_the_active_path_reports_the_path_error() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("one")).expect("append");
    let error = anchor_error(&store, "deadbeef");
    assert!(
        error.contains("compaction firstKeptEntryId is not a real entry on the active path"),
        "{error}"
    );
    store.close().expect("close");
}
