//! `child_mailbox` builds a child's durable mailbox from its sidecar file.
//! The sub-agent runner only calls the builder; this is the runtime half of
//! resuming an interrupted child with parent messages it had not read.

use super::child_mailbox;

#[test]
fn unread_parent_messages_are_restored_and_leave_the_sidecar_when_drained() {
    let dir = tempfile::tempdir().expect("dir");
    let transcript = dir.path().join("t1-child.jsonl");
    std::fs::write(&transcript, "").expect("transcript file");
    let sidecar = otto_session::transcript_sidecar_path(&transcript, "inbox.json");
    std::fs::write(
        &sidecar,
        r#"[{"seq":0,"task_id":"t1","kind":"message","text":"[parent-message] use the v2 API","usage":null,"id":"in_1"}]"#,
    )
    .expect("pending parent message");

    let mailbox = child_mailbox()(transcript.to_str().expect("utf-8 path"));

    let restored = mailbox.snapshot();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].text, "[parent-message] use the v2 API");
    mailbox.drain().expect("drain");
    assert!(!sidecar.exists(), "delivered messages leave the sidecar");
}

#[test]
fn a_corrupt_sidecar_is_reported_to_the_child_in_its_first_notification() {
    let dir = tempfile::tempdir().expect("dir");
    let transcript = dir.path().join("t1-child.jsonl");
    std::fs::write(&transcript, "").expect("transcript file");
    let sidecar = otto_session::transcript_sidecar_path(&transcript, "inbox.json");
    std::fs::write(&sidecar, "not json").expect("corrupt sidecar");

    let mailbox = child_mailbox()(transcript.to_str().expect("utf-8 path"));

    let notices = mailbox.snapshot();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0].text.starts_with("[parent-message] "),
        "{:?}",
        notices[0].text
    );
}
