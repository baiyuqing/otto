//! Listed-candidate path validation, the identity check before an archive
//! move, the lease release after a failed prepare, and `Prepared`'s Debug.

use std::fs;
use std::path::PathBuf;

use chrono::{TimeZone, Utc};
use otto_transcript::{CURRENT_VERSION, Header};

use super::*;

const SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

struct Session {
    _temp: tempfile::TempDir,
    root: PathBuf,
    workspace: String,
    key: String,
    path: PathBuf,
}

/// A closed session under its own root, with the workspace in the same
/// temporary tree.
fn session() -> Session {
    let temp = tempfile::tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    let workspace = otto_workspace::path::canonical_workspace(&workspace).expect("canonical");
    let key = otto_workspace::identity::session_key(&workspace).expect("key");
    let root = temp.path().join("root");
    let header = Header {
        version: CURRENT_VERSION,
        id: SESSION_ID.into(),
        workspace: workspace.clone(),
        provider: "openai-compatible".into(),
        profile: "local".into(),
        model: "test-model".into(),
        created_at: Utc.timestamp_opt(1, 0).single().expect("time"),
    };
    let store = Store::create(&root, header).expect("create store");
    let path = PathBuf::from(store.path());
    store.close().expect("close");
    Session {
        _temp: temp,
        root,
        workspace: workspace.clone(),
        key,
        path,
    }
}

fn outside_error(result: Result<(String, String, String, String), PiError>) {
    let error = result.expect_err("outside the workspace directory");
    assert_eq!(
        error.to_string(),
        "invalid session: listed session candidate is outside the expected workspace directory"
    );
    assert_eq!(error.kind(), otto_transcript::PiErrorKind::Invalid);
}

#[test]
fn a_listed_candidate_in_another_workspace_directory_is_rejected() {
    let s = session();
    let other = s.root.join("0000000000000000").join("x.jsonl");
    outside_error(validate_listed_candidate_path(
        &s.root,
        &s.workspace,
        &other,
        crate::PLAINTEXT_TRANSCRIPT_SUFFIX,
    ));
    // The same name in the expected directory is accepted.
    let own = s.root.join(&s.key).join("x.jsonl");
    let (_, _, basename, candidate) = validate_listed_candidate_path(
        &s.root,
        &s.workspace,
        &own,
        crate::PLAINTEXT_TRANSCRIPT_SUFFIX,
    )
    .expect("expected directory");
    assert_eq!(basename, "x.jsonl");
    assert_eq!(Path::new(&candidate), own);
}

#[test]
fn a_listed_passphrase_candidate_is_accepted_with_its_own_suffix() {
    let s = session();
    let name = format!("x{}", crate::PASSPHRASE_TRANSCRIPT_SUFFIX);
    let path = s.root.join(&s.key).join(&name);
    let (_, _, basename, _) = validate_listed_candidate_path(
        &s.root,
        &s.workspace,
        &path,
        crate::PASSPHRASE_TRANSCRIPT_SUFFIX,
    )
    .expect("a passphrase transcript with the passphrase suffix");
    assert_eq!(basename, name);
}

fn identity_of(s: &Session) -> impl FnOnce(&str) -> Result<(String, String), PiError> + '_ {
    |_| Ok((SESSION_ID.to_string(), s.workspace.clone()))
}

#[test]
fn archive_refuses_a_path_that_names_another_file_than_the_locked_one() {
    let s = session();
    let copy = s.path.with_file_name("copy-of-session");
    fs::copy(&s.path, &copy).expect("copy");
    let other = fs::metadata(&copy).expect("metadata of another regular file");

    let error = archive_open_file(
        &s.root,
        &s.workspace,
        &s.path,
        crate::PLAINTEXT_TRANSCRIPT_SUFFIX,
        &other,
        identity_of(&s),
    )
    .expect_err("identity changed");

    assert_eq!(
        error.to_string(),
        "invalid session: session path identity changed before archive"
    );
    assert!(s.path.is_file());
    let archived = s.root.join(&s.key).join("archive");
    assert!(!archived.join(s.path.file_name().expect("name")).exists());

    let own = fs::metadata(&s.path).expect("metadata");
    let result = archive_open_file(
        &s.root,
        &s.workspace,
        &s.path,
        crate::PLAINTEXT_TRANSCRIPT_SUFFIX,
        &own,
        identity_of(&s),
    )
    .expect("the locked file itself is archived");
    assert_eq!(result.id, SESSION_ID);
    assert!(!s.path.exists());
    assert!(archived.join(s.path.file_name().expect("name")).is_file());
}

#[test]
fn a_prepare_that_fails_after_acquiring_the_lease_releases_it() {
    let s = session();
    lease::create_lease_dir(&s.path, 60).expect("lease dir");
    // The header no longer parses, so reading the session fails after the
    // lease was acquired.
    fs::write(&s.path, b"not a session header\n").expect("corrupt");

    Prepared::prepare(&s.path, None).expect_err("an unreadable session");

    let heartbeat = fs::read(lease::lease_dir(&s.path).join("heartbeat")).expect("heartbeat");
    let record: serde_json::Value = serde_json::from_slice(&heartbeat).expect("heartbeat JSON");
    assert_eq!(record["epoch"], 1);
    assert_eq!(record["released"], true);
}

#[test]
fn prepared_debug_shows_the_path_and_the_session_info() {
    let s = session();
    let prepared = Prepared::prepare(&s.path, None).expect("prepare");
    let text = format!("{prepared:?}");
    let expected_start = format!(
        "Prepared {{ path: {:?}, info: {:?}",
        s.path.to_string_lossy(),
        prepared.info()
    );
    assert!(text.starts_with(&expected_start), "{text}");
    assert!(text.ends_with(", .. }"), "{text}");
    prepared.close().expect("close");
}

#[test]
fn a_listed_candidate_without_the_transcript_suffix_is_rejected() {
    let s = session();
    let path = s.root.join(&s.key).join("x.txt");
    outside_error(validate_listed_candidate_path(
        &s.root,
        &s.workspace,
        &path,
        crate::PLAINTEXT_TRANSCRIPT_SUFFIX,
    ));
}
