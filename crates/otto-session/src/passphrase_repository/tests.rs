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
    crate::workspace::initialize(workspace.path(), "").unwrap();
    let canonical = otto_platform::fsops::canonical_workspace(workspace.path()).unwrap();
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
async fn plaintext_paths_children_and_forks_are_refused() {
    let fixture = fixture();
    let repository = open_repository(&fixture, PASSPHRASE);
    let path = saved(&fixture, &repository, ID).await;
    let plaintext = session_directory(&fixture).join(format!("{ID}.jsonl"));
    std::fs::write(&plaintext, "").unwrap();
    let plaintext = plaintext.to_string_lossy().into_owned();
    assert!(
        repository
            .prepare_listed(&fixture.root, &fixture.workspace, &plaintext, None)
            .is_err()
    );
    assert!(repository.prepare(&plaintext, None).is_err());
    let listed = repository
        .list(&fixture.root, &fixture.workspace, "", 10)
        .unwrap();
    assert_eq!(listed.sessions.len(), 1, "the plaintext file is not listed");
    assert_eq!(
        repository
            .create_child_lazy(&path, "child", header(&fixture, OTHER_ID), None)
            .err()
            .unwrap(),
        CHILD_TRANSCRIPTS_UNAVAILABLE
    );
    assert_eq!(repository.fork_points(&path).unwrap_err(), FORK_UNAVAILABLE);
    assert!(repository.fork(&path, None, OTHER_ID, None).is_err());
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
