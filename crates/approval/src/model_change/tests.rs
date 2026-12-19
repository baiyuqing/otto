use super::*;
use otto_config_store::{ModelChangeMetadata, ProviderField, ProviderType};
use otto_core::approval::{ApplicationState, Authority, Kind, Scope, Subject};
use std::path::Path;

/// SHA-256 of the empty input (FIPS 180-2 test vector).
const SHA256_EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
/// SHA-256 of `abc` (FIPS 180-2 test vector).
const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

const CONFIG: &str = "default_model = \"local/big\"\n\n\
    [providers.local]\ntype = \"openai-compatible\"\nbase_url = \"https://example.test/v1\"\n\
    api_key_env = \"LOCAL_KEY\"\n\n\
    [providers.local.models.big]\n\n\
    [providers.local.models.small]\n";

fn set_default(model: &str) -> ModelChange {
    ModelChange::SetDefaultModel {
        model: model.into(),
    }
}

fn request(artifact: &Artifact, state: State) -> Request {
    let details = serde_json::to_string(artifact).expect("serialize artifact");
    Request {
        options: vec![],
        schema_version: 1,
        id: "model-change-1".into(),
        revision: 2,
        kind: Kind::Authorization,
        authority: artifact.authority(),
        scope: Scope {
            workspace: "/w".into(),
            session_id: String::new(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: String::new(),
            source: "config".into(),
            id: "change".into(),
            version: crate::service::digest(&details),
            details,
        },
        title: "Change model".into(),
        reason: "test".into(),
        persistent: false,
        blocking: true,
        created_at: 0,
        expires_at: None,
        state,
        decision: None,
        application: ApplicationState::NotStarted,
        application_error: String::new(),
        review: None,
    }
}

/// A config file in a temporary directory and an artifact prepared from the
/// preview of switching `default_model` to `local/small`.
fn prepared() -> (tempfile::TempDir, Adapter, Artifact) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, CONFIG).expect("write config");
    let change = set_default("local/small");
    let preview = otto_config_store::preview_model_change(&path, &change).expect("preview");
    let artifact = Artifact::prepare(change, &preview);
    (dir, Adapter { path }, artifact)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read config")
}

fn switched() -> String {
    CONFIG.replace("\"local/big\"", "\"local/small\"")
}

#[test]
fn authority_is_consent_for_provider_connection_changes_and_durable_otherwise() {
    let artifact = |change| Artifact {
        change,
        before: String::new(),
        after: String::new(),
        diff: String::new(),
    };
    let field = |field| ModelChange::SetProviderField {
        provider: "local".into(),
        field,
        value: "x".into(),
    };
    let provider = ModelChange::SetProvider {
        provider: "local".into(),
        provider_type: ProviderType::OpenAiCompatible,
        base_url: None,
        api_key_env: None,
        api_version: None,
        workspace_id_env: None,
    };
    assert_eq!(artifact(provider).authority(), Authority::Consent);
    assert_eq!(
        artifact(field(ProviderField::BaseUrl)).authority(),
        Authority::Consent
    );
    assert_eq!(
        artifact(field(ProviderField::ApiKeyEnv)).authority(),
        Authority::Consent
    );
    assert_eq!(
        artifact(field(ProviderField::ApiVersion)).authority(),
        Authority::Durable
    );
    assert_eq!(
        artifact(set_default("local/small")).authority(),
        Authority::Durable
    );
}

#[test]
fn prepare_keeps_sha256_hex_of_both_snapshots_and_the_redacted_diff() {
    let preview = ModelChangePreview {
        original: b"abc".to_vec(),
        updated: Vec::new(),
        metadata: ModelChangeMetadata {
            operation: "set default model",
            target: "local/small".into(),
            field: None,
        },
        redacted_diff: "synthetic diff".into(),
    };
    let artifact = Artifact::prepare(set_default("local/small"), &preview);
    assert_eq!(artifact.before, SHA256_ABC);
    assert_eq!(artifact.after, SHA256_EMPTY);
    assert_eq!(artifact.diff, "synthetic diff");
    assert_eq!(artifact.change, set_default("local/small"));
}

#[test]
fn details_shows_the_diff_the_typed_operation_and_the_restart_note() {
    let artifact = Artifact {
        change: set_default("local/small"),
        before: SHA256_ABC.into(),
        after: SHA256_EMPTY.into(),
        diff: "synthetic diff".into(),
    };
    let adapter = Adapter {
        path: "unused.toml".into(),
    };
    let details = adapter
        .details(&request(&artifact, State::Pending))
        .expect("details");
    assert_eq!(
        details,
        "synthetic diff\n\nOperation: {\n  \"SetDefaultModel\": {\n    \"model\": \"local/small\"\n  }\n}\n\
         Restart Otto after saving to apply model and provider changes."
    );
}

#[test]
fn details_and_apply_refuse_details_that_do_not_match_the_subject_version() {
    let (_dir, adapter, artifact) = prepared();
    let mut tampered = request(&artifact, State::Approved);
    tampered.subject.version = crate::service::digest("other details");
    assert!(matches!(adapter.details(&tampered), Err(Error::Conflict)));
    assert!(matches!(adapter.apply(&tampered), Err(Error::Conflict)));
    assert_eq!(read(&adapter.path), CONFIG);
}

#[test]
fn apply_writes_an_approved_change_once_and_is_idempotent() {
    let (_dir, adapter, artifact) = prepared();
    let approved = request(&artifact, State::Approved);
    adapter.apply(&approved).expect("apply");
    assert_eq!(read(&adapter.path), switched());
    // The file already holds the approved result: a second apply succeeds
    // without another write.
    adapter.apply(&approved).expect("apply again");
    assert_eq!(read(&adapter.path), switched());
}

#[test]
fn apply_leaves_the_file_unchanged_for_a_request_that_is_not_approved() {
    let (_dir, adapter, artifact) = prepared();
    for state in [State::Pending, State::Rejected, State::Expired] {
        adapter
            .apply(&request(&artifact, state))
            .expect("no-op for an undecided or refused request");
        assert_eq!(read(&adapter.path), CONFIG, "{state:?}");
    }
}

#[test]
fn apply_refuses_a_file_changed_after_the_preview() {
    let (_dir, adapter, artifact) = prepared();
    let edited = CONFIG.replace("[providers.local.models.small]\n", "");
    std::fs::write(&adapter.path, &edited).expect("edit config");
    assert!(matches!(
        adapter.apply(&request(&artifact, State::Approved)),
        Err(Error::Conflict)
    ));
    assert_eq!(read(&adapter.path), edited);
}

#[test]
fn apply_treats_a_missing_file_as_empty_and_refuses_it_as_changed() {
    let (_dir, adapter, artifact) = prepared();
    std::fs::remove_file(&adapter.path).expect("remove config");
    assert!(matches!(
        adapter.apply(&request(&artifact, State::Approved)),
        Err(Error::Conflict)
    ));
    assert!(!adapter.path.exists());
}

#[test]
fn apply_reports_unavailable_when_the_file_cannot_be_read() {
    let (dir, _adapter, artifact) = prepared();
    // Reading a directory fails with an error other than NotFound.
    let adapter = Adapter {
        path: dir.path().to_path_buf(),
    };
    assert!(matches!(
        adapter.apply(&request(&artifact, State::Approved)),
        Err(Error::Unavailable)
    ));
}

#[test]
fn apply_refuses_when_the_new_preview_does_not_produce_the_approved_result() {
    let (_dir, adapter, mut artifact) = prepared();
    // The current file still matches `before`, but the approved result is a
    // different file than the one the typed change now produces.
    artifact.after = SHA256_ABC.into();
    assert!(matches!(
        adapter.apply(&request(&artifact, State::Approved)),
        Err(Error::Conflict)
    ));
    assert_eq!(read(&adapter.path), CONFIG);
}
