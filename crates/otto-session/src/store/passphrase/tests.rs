use super::*;
use otto_core::model::{Block, Role};
use otto_core::session::{
    TURN_CUSTOM_TYPE, TurnOutcome, TurnRecord, TurnTrigger, encode_turn_record,
};

const ID: &str = "0123456789abcdef0123456789abcdef";
const WORKSPACE: &str = "synthetic-workspace";
const PASSPHRASE: &[u8] = b"synthetic test passphrase only";
const TURN: &str = "synthetic-turn";

fn create(directory: &Path) -> Store {
    Store::create_passphrase_transcript(
        directory,
        Header {
            version: CURRENT_VERSION,
            id: ID.into(),
            workspace: directory.to_str().unwrap().into(),
            provider: "openai-compatible".into(),
            profile: "test".into(),
            model: "test".into(),
            created_at: Utc::now(),
        },
        WORKSPACE,
        PASSPHRASE,
    )
    .unwrap()
}

fn append_turn(store: &Store, record: TurnRecord) -> Result<(), PiError> {
    store.append_custom_entry(TURN_CUSTOM_TYPE, &encode_turn_record(&record))
}

fn start(store: &Store) -> Result<(), PiError> {
    append_turn(store, TurnRecord::started(TURN, TurnTrigger::User, 1, None))
}

fn reopen(directory: &Path) -> Store {
    Store::open_passphrase_transcript(directory, ID, WORKSPACE, PASSPHRASE).unwrap()
}

#[test]
fn turn_requires_both_frames_before_start_and_only_its_end_can_use_the_last_frame() {
    use crate::encrypted::MAX_RECORDS;

    let dir = tempfile::tempdir().unwrap();
    let store = create(dir.path());
    // Two initial Pi records plus these markers leave exactly two frames.
    for _ in 0..MAX_RECORDS - 4 {
        store
            .append_custom_entry("synthetic.marker", "null")
            .unwrap();
    }
    start(&store).unwrap();
    for record in [
        TurnRecord::started("other", TurnTrigger::User, 1, None),
        TurnRecord::ended("other", TurnOutcome::Completed),
    ] {
        assert!(append_turn(&store, record).is_err());
    }
    assert!(store.append_custom_entry(TURN_CUSTOM_TYPE, "null").is_err());
    assert!(
        store
            .append_message(&message("cannot take the last frame"))
            .is_err()
    );
    append_turn(&store, TurnRecord::ended(TURN, TurnOutcome::Cancelled)).unwrap();
    store.close().unwrap();
    let store = reopen(dir.path());
    assert!(Session::interrupted_turn(&store).is_none());

    let dir = tempfile::tempdir().unwrap();
    let store = create(dir.path());
    for _ in 0..MAX_RECORDS - 3 {
        store
            .append_custom_entry("synthetic.marker", "null")
            .unwrap();
    }
    assert!(start(&store).is_err());
    // Rejected Start did not write or poison the journal.
    store
        .append_message(&message("fits in the final frame"))
        .unwrap();
    store.close().unwrap();
    assert_eq!(reopen(dir.path()).messages().len(), 1);
}

#[test]
fn turn_reserves_ciphertext_bytes_and_drops_only_the_oversized_diagnostic() {
    use crate::encrypted::{MAX_CONTAINER_BYTES, MAX_RECORD_BYTES};

    let dir = tempfile::tempdir().unwrap();
    let store = create(dir.path());
    let path = dir.path().join(format!("{ID}{PASSPHRASE_SUFFIX}"));
    let len = || std::fs::metadata(&path).unwrap().len() as usize;
    let append_padding = |bytes: usize| {
        store.append_custom_entry("synthetic.padding", &format!("\"{}\"", "x".repeat(bytes)))
    };
    let large = MAX_RECORD_BYTES - 1024;
    for _ in 0..15 {
        append_padding(large).unwrap();
    }
    start(&store).unwrap();
    // Measure actual frame + Pi overhead for this kind of record. Timestamps may
    // vary slightly in width; leave a margin while excluding a second payload.
    let before = len();
    append_padding(0).unwrap();
    let overhead = len() - before;
    let remaining = MAX_CONTAINER_BYTES - len();
    if remaining > large {
        append_padding(remaining / 2).unwrap();
    }
    append_padding(MAX_CONTAINER_BYTES - len() - overhead - 512).unwrap();
    let before = len();
    assert!(append_padding(256).is_err());
    assert_eq!(len(), before);
    let terminal = TurnRecord::failed(TURN, &"x".repeat(4096));
    append_turn(&store, terminal).unwrap();
    assert!(len() <= MAX_CONTAINER_BYTES);
    store.close().unwrap();
    let store = reopen(dir.path());
    let state = store.lock().unwrap();
    let data = state
        .entries
        .last()
        .unwrap()
        .custom
        .as_ref()
        .unwrap()
        .data
        .as_ref()
        .unwrap();
    assert_eq!(
        otto_core::session::decode_turn_record(data.get()),
        Some(TurnRecord::ended(TURN, TurnOutcome::Failed))
    );
}

fn message(text: &str) -> Message {
    Message {
        role: Role::User,
        blocks: vec![Block::text(text)],
        created_at: Utc::now(),
        ..Message::default()
    }
}

#[test]
fn encrypted_pi_transcript_round_trips_and_appends_without_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let id = "0123456789abcdef0123456789abcdef";
    let passphrase = b"synthetic test passphrase only";
    let marker = "synthetic transcript body only";
    let workspace = "synthetic-workspace";
    let header = Header {
        version: CURRENT_VERSION,
        id: id.into(),
        workspace: dir.path().to_str().unwrap().into(),
        provider: "openai-compatible".into(),
        profile: "test".into(),
        model: "test".into(),
        created_at: Utc::now(),
    };
    let open = |passphrase: &[u8]| {
        Store::open_passphrase_transcript(dir.path(), id, workspace, passphrase)
    };
    let store =
        Store::create_passphrase_transcript(dir.path(), header, workspace, passphrase).unwrap();
    store.append_message(&message(marker)).unwrap();
    store.close().unwrap();
    let path = dir.path().join(format!("{id}.jsonl.ottoenc"));
    let before = std::fs::read(&path).unwrap();
    assert!(open(b"different synthetic passphrase").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let store = open(passphrase).unwrap();
    assert_eq!(store.messages().len(), 1);
    store.append_message(&message("second turn")).unwrap();
    store.close().unwrap();
    assert_eq!(open(passphrase).unwrap().messages().len(), 2);
    for file in dir.path().read_dir().unwrap() {
        let file = file.unwrap().path();
        assert_eq!(file, path);
        let ciphertext = std::fs::read(file).unwrap();
        assert!(
            !ciphertext
                .windows(marker.len())
                .any(|bytes| bytes == marker.as_bytes())
        );
    }
}

#[test]
fn listing_finds_marked_transcripts_by_suffix_without_the_passphrase() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    assert!(
        list_passphrase_transcripts(&missing, 20)
            .unwrap()
            .sessions
            .is_empty()
    );

    create(dir.path()).close().unwrap();
    let unmarked = "fedcba9876543210fedcba9876543210";
    std::fs::write(
        dir.path().join(format!("{unmarked}{PASSPHRASE_SUFFIX}")),
        b"synthetic bytes without the container marker",
    )
    .unwrap();
    std::fs::write(dir.path().join(format!("{ID}.jsonl")), b"{}\n").unwrap();
    std::fs::write(
        dir.path().join(format!("not-an-id{PASSPHRASE_SUFFIX}")),
        b"",
    )
    .unwrap();

    let listed = list_passphrase_transcripts(dir.path(), 20).unwrap();
    let rows: Vec<_> = listed
        .sessions
        .iter()
        .map(|row| (row.id.as_str(), row.path.as_str(), row.current))
        .collect();
    let path = encrypted_path(dir.path(), ID);
    assert_eq!(rows, [(ID, path.as_str(), false)]);
    assert_eq!(listed.skipped, 1, "the unmarked candidate is skipped");
    assert!(list_passphrase_transcripts(dir.path(), 0).is_err());
}
