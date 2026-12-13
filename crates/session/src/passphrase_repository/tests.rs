use super::*;
use otto_core::model::{Block, Message, Role};
use otto_core::session::CURRENT_VERSION;

const PASSPHRASE: &[u8] = b"synthetic test passphrase only";
const PROMPT: &str = "synthetic encrypted repository prompt";

struct Fixture {
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    root: PathBuf,
    workspace: String,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    otto_workspace::identity::initialize(workspace.path(), "").unwrap();
    let canonical = otto_workspace::path::canonical_workspace(workspace.path()).unwrap();
    Fixture {
        root: root.path().to_path_buf(),
        workspace: canonical,
        _dirs: (root, workspace),
    }
}

fn open_repository(fixture: &Fixture, passphrase: &[u8]) -> PassphraseSessionRepository {
    PassphraseSessionRepository::new(&fixture.workspace, Zeroizing::new(passphrase.to_vec()))
        .unwrap()
}

fn header(fixture: &Fixture, id: &str) -> Header {
    Header {
        version: CURRENT_VERSION,
        id: id.into(),
        workspace: fixture.workspace.clone(),
        provider: "openai-compatible".into(),
        profile: "synthetic".into(),
        model: "synthetic-model".into(),
        created_at: chrono::Utc::now(),
    }
}

fn message(text: &str) -> Message {
    Message {
        role: Role::User,
        blocks: vec![Block::text(text)],
        created_at: chrono::Utc::now(),
        ..Message::default()
    }
}

fn session_directory(fixture: &Fixture) -> PathBuf {
    crate::session_directory(&fixture.root, &fixture.workspace).unwrap()
}

fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = match std::fs::read_dir(directory) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

/// A transcript with one user message, closed, and its path.
async fn saved(fixture: &Fixture, repository: &PassphraseSessionRepository, id: &str) -> String {
    let session = repository
        .create_lazy(&fixture.root, header(fixture, id), Some(30))
        .unwrap();
    session.append(message(PROMPT)).await.unwrap();
    let path = session.path();
    SessionHandle::close(session.as_ref()).unwrap();
    path
}

const ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_ID: &str = "fedcba9876543210fedcba9876543210";

#[tokio::test]
async fn lazy_create_writes_on_first_append_and_lists_reopens_and_marks_current() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let session = repository
        .create_lazy(&fixture.root, header(&fixture, ID), Some(30))
        .unwrap();
    assert!(session.path().is_empty());
    assert!(names(&session_directory(&fixture)).is_empty());

    session.append(message(PROMPT)).await.unwrap();
    let path = session.path();
    assert_eq!(
        names(&session_directory(&fixture)),
        [format!("{ID}{PASSPHRASE_TRANSCRIPT_SUFFIX}")],
        "no lease directory or plaintext file beside the transcript"
    );
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        !bytes
            .windows(PROMPT.len())
            .any(|window| window == PROMPT.as_bytes())
    );

    let listed = repository
        .list(&fixture.root, &fixture.workspace, &path, 10)
        .unwrap();
    assert_eq!(listed.sessions.len(), 1);
    assert!(listed.sessions[0].current);
    assert_eq!(listed.sessions[0].id, ID);
    assert_eq!(listed.sessions[0].name, PROMPT);
    assert_eq!(listed.sessions[0].last_user_text, PROMPT);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(
        names(&session_directory(&fixture)),
        [format!("{ID}{PASSPHRASE_TRANSCRIPT_SUFFIX}")],
    );

    // The open writer holds the lock, so a second open is refused.
    let busy = repository
        .prepare_listed(&fixture.root, &fixture.workspace, &path, None)
        .err()
        .unwrap();
    assert_eq!(busy.to_string(), OPEN_FAILED);
    SessionHandle::close(session.as_ref()).unwrap();

    let prepared = repository
        .prepare_listed(&fixture.root, &fixture.workspace, &path, None)
        .unwrap();
    assert_eq!(prepared.info().id, ID);
    assert_eq!(prepared.info().model, "synthetic-model");
    let (reopened, warnings) = prepared.activate().unwrap();
    assert!(warnings.is_empty());
    assert_eq!(reopened.messages().len(), 1);
    SessionHandle::close(reopened.as_ref()).unwrap();
}

#[tokio::test]
async fn listing_prefers_the_normalized_session_name_over_the_opening_prompt() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let store = Store::create_passphrase_lazy(
        &fixture.root,
        header(&fixture, ID),
        &repository.workspace_id,
        Arc::clone(&repository.keys),
    )
    .unwrap();
    store.append_message(&message(PROMPT)).unwrap();
    store.rename("  synthetic\n  title  ").unwrap();

    let rows = repository
        .list(&fixture.root, &fixture.workspace, "", 1)
        .unwrap()
        .sessions;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "synthetic title");
    assert_eq!(rows[0].last_user_text, PROMPT);
    store.close().unwrap();
}

#[tokio::test]
async fn listing_keeps_a_previewless_row_for_a_different_passphrase() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let other = open_repository(&fixture, b"another synthetic test passphrase");
    let first = saved(&fixture, &repository, ID).await;
    let second = saved(&fixture, &other, OTHER_ID).await;

    let rows = repository
        .list(&fixture.root, &fixture.workspace, "", 2)
        .unwrap()
        .sessions;
    assert_eq!(rows.len(), 2);
    let readable = rows.iter().find(|row| row.path == first).unwrap();
    assert_eq!(readable.name, PROMPT);
    let unreadable = rows.iter().find(|row| row.path == second).unwrap();
    assert_eq!(unreadable.id, OTHER_ID);
    assert!(unreadable.name.is_empty());
    assert!(unreadable.last_user_text.is_empty());
}

#[tokio::test]
async fn custom_data_reads_a_transcript_its_writer_holds_open() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let session = repository
        .create_lazy(&fixture.root, header(&fixture, ID), None)
        .unwrap();
    session
        .append_custom("synthetic.authority", r#"{"value":1}"#)
        .await
        .unwrap();
    assert_eq!(
        repository
            .custom_data_for(&fixture.root, &fixture.workspace, ID, "synthetic.authority")
            .as_deref(),
        Some(r#"{"value":1}"#)
    );
    let other = open_repository(&fixture, b"another synthetic passphrase");
    assert!(
        other
            .custom_data_for(&fixture.root, &fixture.workspace, ID, "synthetic.authority")
            .is_none()
    );
    SessionHandle::close(session.as_ref()).unwrap();
}

#[tokio::test]
async fn archive_and_delete_handle_the_transcript_sidecars_and_sub_agent_directory() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let directory = session_directory(&fixture);
    let first = saved(&fixture, &repository, ID).await;
    let second = saved(&fixture, &repository, OTHER_ID).await;
    for id in [ID, OTHER_ID] {
        for sidecar in [
            "inputs.json",
            "followups.json",
            "turns.json",
            "inbox.json",
            "reminders.json",
        ] {
            std::fs::write(directory.join(format!("{id}.{sidecar}")), "{}").unwrap();
        }
        std::fs::create_dir(directory.join(id)).unwrap();
    }

    let archived = repository
        .archive(&fixture.root, &fixture.workspace, &first)
        .unwrap();
    assert_eq!(archived.id, ID);
    assert_eq!(
        Path::new(&archived.path),
        directory
            .join("archive")
            .join(format!("{ID}{PASSPHRASE_TRANSCRIPT_SUFFIX}"))
    );
    assert_eq!(
        names(&directory.join("archive")),
        [
            ID.to_string(),
            format!("{ID}{PASSPHRASE_TRANSCRIPT_SUFFIX}")
        ]
    );
    assert!(!names(&directory).iter().any(|name| name.starts_with(ID)));

    let candidates = repository
        .list_for_delete(&fixture.root, &fixture.workspace)
        .unwrap();
    assert_eq!(candidates.len(), 2);
    assert!(candidates.iter().any(|row| row.id == ID && row.archived));

    repository
        .permanent_delete(&fixture.root, &fixture.workspace, &second)
        .unwrap();
    assert!(names(&directory).iter().all(|name| name == "archive"));
    repository
        .permanent_delete(&fixture.root, &fixture.workspace, &archived.path)
        .unwrap();
    assert!(names(&directory.join("archive")).is_empty());
}

#[tokio::test]
async fn another_passphrase_cannot_open_archive_or_delete() {
    let fixture = fixture();
    let path = saved(&fixture, &open_repository(&fixture, PASSPHRASE), ID).await;
    let other = open_repository(&fixture, b"another synthetic passphrase");
    let error = other
        .prepare_listed(&fixture.root, &fixture.workspace, &path, None)
        .err()
        .unwrap();
    assert_eq!(error.to_string(), OPEN_FAILED);
    assert!(other.prepare(&path, None).is_err());
    assert!(
        other
            .archive(&fixture.root, &fixture.workspace, &path)
            .is_err()
    );
    assert!(
        other
            .permanent_delete(&fixture.root, &fixture.workspace, &path)
            .is_err()
    );
    assert!(Path::new(&path).exists());
}

#[tokio::test]
async fn plaintext_paths_are_refused() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    saved(&fixture, &repository, ID).await;
    let plaintext = session_directory(&fixture).join(format!("{ID}.jsonl"));
    std::fs::write(&plaintext, "").unwrap();
    let plaintext = plaintext.to_string_lossy().into_owned();
    assert!(
        repository
            .prepare_listed(&fixture.root, &fixture.workspace, &plaintext, None)
            .is_err()
    );
    assert!(repository.prepare(&plaintext, None).is_err());
    assert!(repository.fork_points(&plaintext).is_err());
    assert!(
        repository
            .create_child_lazy(
                &plaintext,
                &format!("t1-{OTHER_ID}"),
                header(&fixture, OTHER_ID),
                None
            )
            .is_err()
    );
    let listed = repository
        .list(&fixture.root, &fixture.workspace, "", 10)
        .unwrap();
    assert_eq!(listed.sessions.len(), 1, "the plaintext file is not listed");
}

#[tokio::test]
async fn sub_agent_transcripts_are_keyed_from_the_parent_without_another_derivation() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let parent = repository
        .create_lazy(&fixture.root, header(&fixture, ID), None)
        .unwrap();
    parent.append(message(PROMPT)).await.unwrap();
    let parent_path = parent.path();
    assert_eq!(repository.keys.derivations(), 1);

    let name = format!("t1-{OTHER_ID}");
    let (child, reference) = repository
        .create_child_lazy(&parent_path, &name, header(&fixture, OTHER_ID), None)
        .unwrap();
    assert!(
        names(&session_directory(&fixture).join(ID)).is_empty(),
        "creation is lazy"
    );
    child
        .append(message("synthetic child prompt"))
        .await
        .unwrap();
    assert_eq!(child.path(), reference);
    assert_eq!(
        Path::new(&reference),
        session_directory(&fixture)
            .join(ID)
            .join(format!("{name}{PASSPHRASE_TRANSCRIPT_SUFFIX}"))
    );

    let parent_bytes = std::fs::read(&parent_path).unwrap();
    let child_bytes = std::fs::read(&reference).unwrap();
    assert!(child_bytes.starts_with(b"OTTOENC-DRAFT\0\x03\0"));
    assert_eq!(
        child_bytes[16..32],
        parent_bytes[16..32],
        "the parent's salt"
    );
    assert!(
        !child_bytes
            .windows(b"synthetic child prompt".len())
            .any(|window| window == b"synthetic child prompt")
    );

    let jsonl = repository
        .transcript_jsonl(Path::new(&reference), &child_bytes)
        .unwrap();
    let decoded = otto_core::session::decode_pi_file(&jsonl).unwrap();
    assert_eq!(decoded.header.id, OTHER_ID);
    assert_eq!(
        decoded.header.parent_session.as_deref(),
        Some(parent_path.as_str())
    );
    assert!(decoded.entries.last().unwrap().message.is_some());
    assert_eq!(
        repository.keys.derivations(),
        1,
        "a child shares its parent's Argon2id key"
    );
    // A frame still being appended reads as the verified prefix.
    let torn = repository
        .transcript_jsonl(Path::new(&reference), &child_bytes[..child_bytes.len() - 3])
        .unwrap();
    assert_eq!(
        otto_core::session::decode_pi_file(&torn)
            .unwrap()
            .entries
            .len(),
        decoded.entries.len() - 1
    );

    let other = open_repository(&fixture, b"another synthetic passphrase");
    assert!(
        other
            .transcript_jsonl(Path::new(&reference), &child_bytes)
            .is_err()
    );
    assert!(
        repository
            .transcript_jsonl(
                &session_directory(&fixture).join(format!("{name}.jsonl")),
                &child_bytes
            )
            .is_err()
    );
    SessionHandle::close(child.as_ref()).unwrap();
    SessionHandle::close(parent.as_ref()).unwrap();
}

async fn completed_turn(session: &dyn SessionHandle, turn: &str, prompt: &str) {
    use otto_core::session::{
        TURN_CUSTOM_TYPE, TurnOutcome, TurnRecord, TurnTrigger, encode_turn_record,
    };
    let started = encode_turn_record(&TurnRecord::started(turn, TurnTrigger::User, 1, None));
    session
        .append_custom(TURN_CUSTOM_TYPE, &started)
        .await
        .unwrap();
    session.append(message(prompt)).await.unwrap();
    session
        .append(Message {
            role: Role::Assistant,
            blocks: vec![Block::text("synthetic reply")],
            created_at: chrono::Utc::now(),
            finish_reason: Some(otto_core::model::FinishReason::Stop),
            ..Message::default()
        })
        .await
        .unwrap();
    let ended = encode_turn_record(&TurnRecord::ended(turn, TurnOutcome::Completed));
    session
        .append_custom(TURN_CUSTOM_TYPE, &ended)
        .await
        .unwrap();
}

#[tokio::test]
async fn fork_writes_an_encrypted_copy_of_an_open_transcript() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let session = repository
        .create_lazy(&fixture.root, header(&fixture, ID), None)
        .unwrap();
    completed_turn(session.as_ref(), "t1", "synthetic first prompt").await;
    completed_turn(session.as_ref(), "t2", "synthetic second prompt").await;
    let path = session.path();
    let source = std::fs::read(&path).unwrap();

    let points = repository.fork_points(&path).unwrap();
    assert_eq!(points.len(), 2);
    let context = repository
        .fork_context(&path, "synthetic second prompt")
        .unwrap();
    assert_eq!(context.len(), 2, "the first turn's prompt and reply");

    let forked = repository
        .fork(&path, Some(&points[1].entry_id), OTHER_ID, None)
        .unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        source,
        "the source is only read"
    );
    assert_eq!(
        forked.path,
        session_directory(&fixture).join(format!("{OTHER_ID}{PASSPHRASE_TRANSCRIPT_SUFFIX}"))
    );
    let bytes = std::fs::read(&forked.path).unwrap();
    assert!(crate::encrypted::has_passphrase_marker(&bytes));
    assert!(
        !bytes
            .windows(b"synthetic first prompt".len())
            .any(|window| window == b"synthetic first prompt")
    );
    SessionHandle::close(session.as_ref()).unwrap();

    let (reopened, _) = repository
        .prepare(&forked.path.to_string_lossy(), None)
        .unwrap()
        .activate()
        .unwrap();
    assert_eq!(reopened.messages().len(), 2);
    assert_eq!(reopened.forked_from().unwrap().source_session_id, ID);
    SessionHandle::close(reopened.as_ref()).unwrap();
    assert!(
        open_repository(&fixture, b"another synthetic passphrase")
            .fork_points(&path)
            .is_err()
    );
}

#[tokio::test]
async fn recall_searches_a_resumed_encrypted_transcript() {
    use crate::recall::Query;
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let session = repository
        .create_lazy(&fixture.root, header(&fixture, ID), None)
        .unwrap();
    completed_turn(session.as_ref(), "t1", "synthetic recall port 8443").await;
    let path = session.path();
    SessionHandle::close(session.as_ref()).unwrap();

    let (resumed, _) = repository.prepare(&path, None).unwrap().activate().unwrap();
    assert!(resumed.supports_recall());
    let redactor = otto_redact::redactor::Redactor::new(&[]);
    let found = resumed.recall(Query::Search("port 8443"), &redactor);
    assert_eq!(found.items.len(), 1);
    assert!(found.items[0].text.contains("synthetic recall port 8443"));
    SessionHandle::close(resumed.as_ref()).unwrap();
}

fn tool_call(id: &str, name: &str) -> Message {
    Message {
        role: Role::Assistant,
        blocks: vec![Block {
            block_type: otto_core::model::BlockType::ToolCall,
            tool_call_id: id.into(),
            tool_name: name.into(),
            arguments: Some(serde_json::value::RawValue::from_string("{}".into()).unwrap()),
            ..Block::default()
        }],
        created_at: chrono::Utc::now(),
        finish_reason: Some(otto_core::model::FinishReason::ToolCalls),
        ..Message::default()
    }
}

#[tokio::test]
async fn an_interrupted_transcript_reopens_and_replays_only_accepted_calls() {
    use otto_core::session::{
        InterruptedTurn, TURN_CUSTOM_TYPE, TurnOutcome, TurnRecord, TurnTrigger, encode_turn_record,
    };
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let session = repository
        .create_lazy(&fixture.root, header(&fixture, ID), None)
        .unwrap();
    let started = TurnRecord::started("t1", TurnTrigger::User, 1, None);
    session
        .append_custom(TURN_CUSTOM_TYPE, &encode_turn_record(&started))
        .await
        .unwrap();
    session.append(message(PROMPT)).await.unwrap();
    session.append(tool_call("call-1", "read")).await.unwrap();
    let path = session.path();
    SessionHandle::close(session.as_ref()).unwrap();
    let reopen = |replayable: fn(&str) -> bool| {
        let (session, warnings) = repository
            .prepare(&path, None)
            .unwrap()
            .with_replayable(replayable)
            .activate()
            .unwrap();
        let warnings: Vec<String> = warnings.into_iter().map(|w| w.message).collect();
        (session, warnings)
    };

    // An accepted call is left for the agent to run again; nothing is written.
    let before = std::fs::read(&path).unwrap();
    let (session, warnings) = reopen(|name| name == "read");
    assert!(warnings.is_empty());
    let recovery = session.take_recovery().expect("process loss recorded");
    assert_eq!(recovery.cause, crate::RecoveryCause::ProcessLost);
    assert!(recovery.repaired.is_empty());
    assert_eq!(recovery.replayable.len(), 1);
    assert_eq!(
        recovery.interrupted_turn,
        Some(InterruptedTurn {
            turn_id: "t1".into(),
            attempt: 1
        })
    );
    SessionHandle::close(session.as_ref()).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // Otherwise the call gets an interrupted result, and the next turn
    // starts and ends in the encrypted transcript.
    let (session, warnings) = reopen(|_| false);
    assert_eq!(warnings, ["repaired dangling tool call call-1"]);
    let recovery = session.take_recovery().expect("process loss recorded");
    assert_eq!(recovery.repaired.len(), 1);
    assert!(recovery.replayable.is_empty());
    assert_eq!(session.messages().last().unwrap().role, Role::Tool);
    for record in [
        TurnRecord::started("t2", TurnTrigger::Recovery, 2, Some("t1".into())),
        TurnRecord::ended("t2", TurnOutcome::Completed),
    ] {
        session
            .append_custom(TURN_CUSTOM_TYPE, &encode_turn_record(&record))
            .await
            .unwrap();
    }
    SessionHandle::close(session.as_ref()).unwrap();
    let (session, warnings) = reopen(|_| false);
    assert!(warnings.is_empty());
    assert_eq!(session.take_recovery(), None);
    assert_eq!(session.messages().len(), 3);
    SessionHandle::close(session.as_ref()).unwrap();
}

#[tokio::test]
async fn a_torn_final_frame_is_saved_removed_and_reported() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let session = repository
        .create_lazy(&fixture.root, header(&fixture, ID), None)
        .unwrap();
    session.append(message(PROMPT)).await.unwrap();
    session
        .append(message("synthetic second prompt"))
        .await
        .unwrap();
    let path = session.path();
    SessionHandle::close(session.as_ref()).unwrap();
    let full = std::fs::read(&path).unwrap();
    let cut = full.len() - 5;
    std::fs::write(&path, &full[..cut]).unwrap();
    let torn = PathBuf::from(format!("{path}.torn"));

    let (session, warnings) = repository.prepare(&path, None).unwrap().activate().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0]
            .message
            .contains("truncated incomplete final encrypted frame")
    );
    assert_eq!(session.messages().len(), 1);
    let kept = std::fs::metadata(&path).unwrap().len() as usize;
    assert_eq!(std::fs::read(&torn).unwrap(), &full[kept..cut]);
    session
        .append(message("synthetic third prompt"))
        .await
        .unwrap();
    SessionHandle::close(session.as_ref()).unwrap();

    let (session, warnings) = repository.prepare(&path, None).unwrap().activate().unwrap();
    assert!(warnings.is_empty());
    assert_eq!(session.messages().len(), 2);
    SessionHandle::close(session.as_ref()).unwrap();

    // The saved ciphertext moves with the transcript and is deleted with it.
    let archived = repository
        .archive(&fixture.root, &fixture.workspace, &path)
        .unwrap();
    assert!(!torn.exists());
    assert!(PathBuf::from(format!("{}.torn", archived.path)).is_file());
    repository
        .permanent_delete(&fixture.root, &fixture.workspace, &archived.path)
        .unwrap();
    assert!(names(&session_directory(&fixture).join("archive")).is_empty());
}

#[tokio::test]
async fn a_recovered_child_opens_only_unchanged_and_without_replay() {
    use std::os::unix::fs::MetadataExt;
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let parent = repository
        .create_lazy(&fixture.root, header(&fixture, ID), None)
        .unwrap();
    parent.append(message(PROMPT)).await.unwrap();
    let (child, reference) = repository
        .create_child_lazy(
            &parent.path(),
            &format!("t1-{OTHER_ID}"),
            header(&fixture, OTHER_ID),
            None,
        )
        .unwrap();
    child
        .append(message("synthetic child prompt"))
        .await
        .unwrap();
    child.append(tool_call("call-1", "read")).await.unwrap();
    SessionHandle::close(child.as_ref()).unwrap();
    let path = Path::new(&reference);
    let bytes = std::fs::read(path).unwrap();
    let metadata = std::fs::metadata(path).unwrap();
    let identity = (metadata.dev(), metadata.ino());

    // Other contents or another file: nothing is changed.
    let mut other = bytes.clone();
    other.push(0);
    assert!(
        repository
            .open_recovered_child(path, identity, &other)
            .is_err()
    );
    assert!(
        repository
            .open_recovered_child(path, (identity.0, identity.1 + 1), &bytes)
            .is_err()
    );
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    // A children directory replaced by a link to the same files.
    let directory = path.parent().unwrap();
    let saved = directory.with_file_name("saved-children");
    std::fs::rename(directory, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, directory).unwrap();
    assert!(
        repository
            .open_recovered_child(path, identity, &bytes)
            .is_err()
    );
    std::fs::remove_file(directory).unwrap();
    std::fs::rename(&saved, directory).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes);

    // Even a read-only call is settled, not left for replay.
    let store = repository
        .open_recovered_child(path, identity, &bytes)
        .unwrap();
    let recovery = store.take_recovery().expect("process loss recorded");
    assert_eq!(recovery.repaired.len(), 1);
    assert!(recovery.replayable.is_empty());
    assert_eq!(store.messages().last().unwrap().role, Role::Tool);
    store.close().unwrap();
    SessionHandle::close(parent.as_ref()).unwrap();
}

#[test]
fn transcript_stems_are_shared_by_both_suffixes() {
    for name in ["0123.jsonl", "0123.jsonl.ottoenc"] {
        let path = Path::new("/sessions/key").join(name);
        assert_eq!(
            crate::transcript_stem_path(&path),
            Path::new("/sessions/key/0123")
        );
        assert_eq!(
            crate::transcript_sidecar_path(&path, "inbox.json"),
            Path::new("/sessions/key/0123.inbox.json")
        );
    }
}
