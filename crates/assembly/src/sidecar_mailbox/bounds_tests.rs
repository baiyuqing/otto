//! Unit tests of the sidecar mailbox: recovery intent selection, the install
//! modes, the read bound of `load` and the owning-transcript check of the
//! legacy-id migration.

use std::collections::HashSet;
use std::io::Write;

use otto_core::inbox::Notification;
use otto_core::mailbox::{Mailbox, NotificationKind};
use otto_core::model::{InputProvenance, InputSource, InputTransport};

use super::*;

/// The largest sidecar `load` reads: the mailbox's total byte bound plus
/// 8 MiB of JSON overhead.
const MAXIMUM: usize = MAX_MAILBOX_TOTAL_BYTES + 8 * 1024 * 1024;

fn submission(id: &str, session: &str, workspace: &str) -> String {
    serde_json::json!({
        "id": id,
        "session": session,
        "workspace": workspace,
        "text": "draft",
        "provenance": InputProvenance::local(InputSource::Tui),
        "state": "waiting_for_model",
    })
    .to_string()
}

#[test]
fn recoverable_ids_are_the_submissions_of_this_session_and_workspace() {
    let session = crate::builder::SharedSession::memory(otto_transcript::Header {
        id: "session-a".into(),
        workspace: "/workspace/a".into(),
        ..otto_transcript::Header::default()
    });
    let handle = session.handle();
    for (id, session_id, workspace) in [
        ("own", "session-a", "/workspace/a"),
        ("other-session", "session-b", "/workspace/a"),
        ("other-workspace", "session-a", "/workspace/b"),
        ("other-both", "session-b", "/workspace/b"),
    ] {
        handle
            .append_input_submissions(&submission(id, session_id, workspace))
            .unwrap();
    }
    handle
        .append_input_submissions(r#"{"id":"no-workspace","session":"session-a"}"#)
        .unwrap();
    handle.append_input_submissions("not json").unwrap();

    assert_eq!(
        recoverable_local_ids(&session),
        HashSet::from(["own".to_string()])
    );
}

#[test]
fn only_recorded_local_tui_guidance_is_held_back() {
    let inbox = Inbox::default();
    let tui_over_http = InputProvenance {
        source: InputSource::Tui,
        transport: InputTransport::Http,
        ..InputProvenance::default()
    };
    for (id, provenance) in [
        (
            "recorded-local-tui",
            Some(InputProvenance::local(InputSource::Tui)),
        ),
        (
            "unrecorded-local-tui",
            Some(InputProvenance::local(InputSource::Tui)),
        ),
        ("recorded-tui-over-http", Some(tui_over_http)),
        (
            "recorded-local-connector",
            Some(InputProvenance::local(InputSource::Connector)),
        ),
        ("recorded-without-provenance", None),
    ] {
        inbox
            .enqueue(Notification {
                kind: Some(NotificationKind::UserMessage),
                id: id.into(),
                scope: "lost-turn".into(),
                text: "guidance".into(),
                input_provenance: provenance,
                ..Notification::default()
            })
            .unwrap();
    }
    let recorded = HashSet::from(
        [
            "recorded-local-tui",
            "recorded-tui-over-http",
            "recorded-local-connector",
            "recorded-without-provenance",
        ]
        .map(String::from),
    );

    hold_local_input_recovery(&inbox, &recorded);

    let ids: Vec<String> = Mailbox::queued(&inbox)
        .into_iter()
        .map(|entry| entry.notification.id)
        .collect();
    assert_eq!(
        ids,
        [
            "unrecorded-local-tui",
            "recorded-tui-over-http",
            "recorded-local-connector",
            "recorded-without-provenance",
        ]
    );
}

#[test]
fn install_without_a_path_rejects_every_change_before_commit() {
    let inbox = Inbox::new(None);
    install(&inbox, ".inbox.json", || None);

    let error = inbox
        .enqueue(Notification {
            text: "hello".into(),
            ..Notification::default()
        })
        .expect_err("no durable path");

    assert_eq!(
        error,
        otto_core::mailbox::MailboxError::Persist(PersistError::before(
            "the owning session has no durable mailbox path"
        ))
    );
    assert!(inbox.is_empty());
}

#[test]
fn lazy_install_without_a_path_keeps_notifications_in_memory() {
    let inbox = Inbox::new(None);
    install_lazy(&inbox, ".inbox.json", || None);

    inbox
        .enqueue(Notification {
            text: "hello".into(),
            ..Notification::default()
        })
        .expect("process-local until the transcript has a path");

    let queued = inbox.queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].notification.text, "hello");
    assert!(
        queued[0].notification.id.starts_with("in_"),
        "{}",
        queued[0].notification.id
    );
}

#[test]
fn a_sidecar_over_the_bound_reports_the_bound_in_bytes() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("s1.inbox.json");
    std::fs::File::create(&path)
        .expect("sidecar")
        .set_len(MAXIMUM as u64 + 1)
        .expect("sparse sidecar");
    let inbox = Inbox::new(None);

    let warning = load(&inbox, &path).expect("warning");

    assert!(
        warning.contains(&format!("(mailbox sidecar exceeds {MAXIMUM} bytes)")),
        "{warning}"
    );
    assert!(inbox.is_empty());
}

/// A JSON array holding one entry, padded with whitespace to `size` bytes.
fn padded_sidecar(size: usize) -> Vec<u8> {
    let prefix =
        br#"[{"seq":1,"task_id":"","kind":null,"text":"kept","usage":null,"id":"in-kept"}"#;
    let suffix = b"]";
    let mut body = Vec::with_capacity(size);
    body.extend_from_slice(prefix);
    body.resize(size - suffix.len(), b' ');
    body.extend_from_slice(suffix);
    body
}

#[test]
fn a_sidecar_of_exactly_the_bound_is_read_whole() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("s1.inbox.json");
    std::fs::write(&path, padded_sidecar(MAXIMUM)).expect("sidecar");
    let inbox = Inbox::new(None);

    assert_eq!(load(&inbox, &path), None);

    let queued = inbox.queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].seq, 1);
    assert_eq!(queued[0].notification.id, "in-kept");
    assert_eq!(queued[0].notification.text, "kept");
    assert!(path.exists(), "a readable sidecar stays in place");
}

/// Serves `body` through a FIFO at `path`, whose metadata length is zero, so
/// only the bounded read limits what `load` takes.
fn serve_fifo(path: &Path, body: Vec<u8>) -> std::thread::JoinHandle<()> {
    nix::unistd::mkfifo(path, nix::sys::stat::Mode::from_bits_truncate(0o600)).expect("mkfifo");
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let Ok(mut writer) = std::fs::OpenOptions::new().write(true).open(&path) else {
            return;
        };
        // The reader stops after its bound; a broken pipe ends the writer.
        for chunk in body.chunks(1024 * 1024) {
            if writer.write_all(chunk).is_err() {
                return;
            }
        }
    })
}

#[test]
fn a_stream_of_exactly_the_bound_is_read_whole() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("s1.inbox.json");
    let writer = serve_fifo(&path, padded_sidecar(MAXIMUM));
    let inbox = Inbox::new(None);

    let warning = load(&inbox, &path);
    writer.join().expect("writer");

    assert_eq!(warning, None);
    assert_eq!(inbox.queued()[0].notification.id, "in-kept");
}

#[test]
fn a_stream_one_byte_over_the_bound_is_too_large() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("s1.inbox.json");
    let writer = serve_fifo(&path, padded_sidecar(MAXIMUM + 1));
    let inbox = Inbox::new(None);

    let warning = load(&inbox, &path).expect("warning");
    writer.join().expect("writer");

    assert!(
        warning.contains(&format!("(mailbox sidecar exceeds {MAXIMUM} bytes)")),
        "{warning}"
    );
    assert!(inbox.is_empty());
}

const LEGACY_SIDECAR: &str =
    r#"[{"seq":3,"task_id":"t1","kind":"task_finished","text":"done","usage":null}]"#;

/// A legacy sidecar whose transcript is gone gets ids in memory, but the
/// migrated copy is not written: the write checks the owning transcript of
/// each sidecar kind by its suffix.
#[test]
fn a_legacy_migration_is_not_saved_without_the_owning_transcript() {
    for suffix in [
        ".inbox.json",
        ".inputs.json",
        ".followups.json",
        ".turns.json",
    ] {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join(format!("s1{suffix}"));
        std::fs::write(&path, LEGACY_SIDECAR).expect("legacy sidecar");
        let inbox = Inbox::new(None);

        let warning = load(&inbox, &path).expect("warning");

        assert_eq!(
            warning,
            format!(
                "pending inputs in {} were assigned stable legacy ids but the migrated sidecar could not be saved: \
                 {}",
                path.display(),
                PersistError::before(format!(
                    "owning session for {} is unavailable",
                    path.display()
                ))
            ),
            "{suffix}"
        );
        let queued = inbox.queued();
        assert_eq!(queued.len(), 1, "{suffix}");
        assert!(
            queued[0].notification.id.starts_with("in_legacy_"),
            "{suffix}: {}",
            queued[0].notification.id
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("sidecar"),
            LEGACY_SIDECAR,
            "{suffix}: the sidecar is unchanged"
        );
    }
}

#[test]
fn a_legacy_migration_is_saved_beside_its_transcript() {
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(dir.path().join("s1.jsonl"), "").expect("session file");
    let path = dir.path().join("s1.turns.json");
    std::fs::write(&path, LEGACY_SIDECAR).expect("legacy sidecar");
    let inbox = Inbox::new(None);

    assert_eq!(load(&inbox, &path), None);

    let saved: Vec<Entry> =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("sidecar")).expect("json");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].notification.id, inbox.queued()[0].notification.id);
}
