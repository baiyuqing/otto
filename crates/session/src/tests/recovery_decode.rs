//! `Store::read_transcript` and `Store::decode_recovery_bytes`: read-only
//! decoding drops only an unterminated final record that is incomplete JSON;
//! any other damage is an error.

use super::*;

/// The bytes of a closed session with a user and an assistant message.
fn session_bytes(temp: &TempDir) -> (String, Vec<u8>) {
    let (store, _) = new_store(temp);
    store.append_message(&user("question")).expect("append");
    store.append_message(&assistant("answer")).expect("append");
    let path = store.path();
    store.close().expect("close");
    let bytes = fs::read(&path).expect("read");
    (path, bytes)
}

fn texts(messages: &[Message]) -> Vec<String> {
    messages.iter().map(Message::text).collect()
}

#[test]
fn read_transcript_returns_the_resolved_messages_without_writing() {
    let temp = TempDir::new();
    let (path, bytes) = session_bytes(&temp);
    let messages = Store::read_transcript(&path).expect("read transcript");
    assert_eq!(texts(&messages), ["question", "answer"]);
    assert_eq!(messages[0].role, Role::User);
    assert_eq!(fs::read(&path).expect("read"), bytes);
}

#[test]
fn recovery_bytes_of_a_complete_file_decode_to_its_header_and_messages() {
    let temp = TempDir::new();
    let (_, bytes) = session_bytes(&temp);
    let (decoded, messages) = Store::decode_recovery_bytes(&bytes).expect("decode");
    assert_eq!(decoded.header.id, "550e8400-e29b-41d4-a716-446655440000");
    // The runtime entry and the two messages.
    assert_eq!(decoded.entries.len(), 3);
    assert_eq!(texts(&messages), ["question", "answer"]);
}

#[test]
fn recovery_bytes_drop_an_incomplete_final_record() {
    let temp = TempDir::new();
    let (_, mut bytes) = session_bytes(&temp);
    let complete = bytes.len();
    bytes.extend_from_slice(br#"{"type":"message","id":"#);
    let (decoded, messages) = Store::decode_recovery_bytes(&bytes).expect("decode");
    assert_eq!(decoded.entries.len(), 3);
    assert_eq!(texts(&messages), ["question", "answer"]);
    let (expected, _) = Store::decode_recovery_bytes(&bytes[..complete]).expect("decode");
    assert_eq!(decoded.entries.len(), expected.entries.len());
}

#[test]
fn recovery_bytes_reject_a_complete_but_invalid_final_record() {
    let temp = TempDir::new();
    let (_, mut bytes) = session_bytes(&temp);
    bytes.extend_from_slice(br#"{"type":"message"}"#);
    let error = Store::decode_recovery_bytes(&bytes).expect_err("invalid record");
    assert!(error.to_string().contains("session line 5"), "{error}");
}

#[test]
fn recovery_bytes_without_a_newline_report_the_header_error() {
    let error = Store::decode_recovery_bytes(br#"{"type":"session","version":3,"id":"x"#)
        .expect_err("no complete record");
    assert!(error.to_string().contains("session line 1"), "{error}");
}

#[test]
fn recovery_bytes_whose_corrupt_record_ends_with_a_newline_are_rejected() {
    let temp = TempDir::new();
    let (_, mut bytes) = session_bytes(&temp);
    bytes.extend_from_slice(b"{\"type\":\"message\",\n");
    let error = Store::decode_recovery_bytes(&bytes).expect_err("corrupt record");
    assert!(error.to_string().contains("session line 5"), "{error}");
}
