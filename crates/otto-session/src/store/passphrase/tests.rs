use super::*;
use otto_core::model::{Block, Role};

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
