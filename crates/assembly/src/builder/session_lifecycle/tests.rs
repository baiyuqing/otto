//! Tests of the builder's error redaction, runtime resolution for sessions,
//! runtime recording and fork queries in `session_lifecycle.rs`.

use super::*;
use otto_core::model::Role;
use otto_redact::redactor::REDACTION_MARKER;
use otto_transcript::{FORK_SCHEMA_VERSION, ForkRecord, SessionInfo};

fn fixture_builder(root: &Path) -> Builder {
    crate::fixtures::builder(root, &root.join("sessions"))
}

fn metadata(profile: &str, provider: &str, model: &str) -> RuntimeMetadata {
    RuntimeMetadata {
        profile: profile.into(),
        provider: provider.into(),
        model: model.into(),
    }
}

fn selection(profile: &str, model: &str, thinking: Option<&str>) -> RecordedSelection {
    RecordedSelection {
        runtime: metadata(profile, "openai-compatible", model),
        thinking: thinking.map(str::to_string),
    }
}

const INVALID_THINKING: &str = "invalid thinking: must be one of low, medium, high, xhigh, max";

#[test]
fn redact_error_hides_secrets_and_yields_nothing_when_the_secret_set_is_incomplete() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    assert_eq!(
        builder.redact_error("provider rejected key sk-alpha-secret", None),
        format!("provider rejected key {REDACTION_MARKER}")
    );
    assert_eq!(
        builder.redact_error("connection refused", None),
        "connection refused"
    );

    builder.sandbox_secrets_complete = false;
    assert_eq!(builder.redact_error("connection refused", None), "");
}

#[test]
fn resolve_session_selects_the_recorded_model_over_command_line_and_environment_selectors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    let shared = builder.shared_mut();
    shared.overrides.model = "alpha/gpt-alpha".into();
    shared
        .environment
        .insert("OTTO_MODEL".into(), "alpha/gpt-alpha".into());

    let runtime = builder
        .resolve_session(&metadata("beta/gpt-beta", "openai-compatible", "gpt-beta"))
        .expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "beta/gpt-beta");
    assert_eq!(runtime.model, "gpt-beta");
    assert_eq!(runtime.api_key, "sk-beta-secret");

    // A profile that is not a selector is history only: `default_model` applies.
    let runtime = builder
        .resolve_session(&metadata("legacy", "openai-compatible", "gpt-beta"))
        .expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "alpha/gpt-alpha");
}

#[test]
fn resolve_session_ignores_a_command_line_provider() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    builder.shared_mut().overrides.provider = "alpha".into();
    let runtime = builder
        .resolve_session(&metadata("beta/gpt-beta", "openai-compatible", "gpt-beta"))
        .expect("a provider without a model must not reach resolution");
    assert_eq!(runtime.model_selector.to_string(), "beta/gpt-beta");
}

#[test]
fn resolve_model_selector_wins_over_command_line_model_provider_and_base_url() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    let overrides = &mut builder.shared_mut().overrides;
    overrides.model = "alpha/gpt-alpha".into();
    overrides.provider = "alpha".into();
    overrides.base_url = "https://gw.example.com/override/v1".into();

    let runtime = builder.resolve_model("beta/gpt-beta").expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "beta/gpt-beta");
    assert_eq!(runtime.provider_name, "beta");
    assert_eq!(runtime.model, "gpt-beta");
    assert_eq!(runtime.base_url, "https://gw.example.com/v1");
    assert_eq!(runtime.api_key, "sk-beta-secret");

    assert_eq!(
        builder.resolve_model("missing/model").expect_err("unknown"),
        "unknown provider \"missing\" in model selector \"missing/model\""
    );
}

fn memory_session(profile: &str, provider: &str, model: &str) -> SharedSession {
    SharedSession::memory(Header {
        id: "runtime-session".into(),
        profile: profile.into(),
        provider: provider.into(),
        model: model.into(),
        ..Header::default()
    })
}

fn header_runtime(session: &SharedSession) -> (String, String, String) {
    let header = session.header();
    (header.profile, header.provider, header.model)
}

#[test]
fn update_session_runtime_records_the_runtime_when_any_one_header_field_differs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let runtime = crate::fixtures::initial_runtime(&builder);
    let resolved = (
        "alpha/gpt-alpha".to_string(),
        "openai-compatible".to_string(),
        "gpt-alpha".to_string(),
    );
    for (profile, provider, model) in [
        ("legacy", "openai-compatible", "gpt-alpha"),
        ("alpha/gpt-alpha", "claude", "gpt-alpha"),
        ("alpha/gpt-alpha", "openai-compatible", "gpt-old"),
    ] {
        let session = memory_session(profile, provider, model);
        builder
            .update_session_runtime(&session, &runtime)
            .expect("update");
        assert_eq!(
            header_runtime(&session),
            resolved,
            "header ({profile}, {provider}, {model})"
        );
    }
}

#[test]
fn update_session_runtime_returns_the_thinking_record_failure() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let mut runtime = crate::fixtures::initial_runtime(&builder);
    runtime.thinking = "extreme".into();
    let session = memory_session("alpha/gpt-alpha", "openai-compatible", "gpt-alpha");
    assert_eq!(
        builder.update_session_runtime(&session, &runtime),
        Err(INVALID_THINKING.to_string())
    );
}

#[test]
fn update_session_runtime_leaves_the_header_alone_when_the_boundary_is_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    // A secret equal to the workspace path closes the boundary.
    builder.sandbox_secrets = vec![builder.workspace_path.clone()];
    let runtime = crate::fixtures::initial_runtime(&builder);
    assert!(!builder.boundary_allows_dynamic(Some(&runtime)));
    let session = memory_session("legacy", "claude", "gpt-old");
    builder
        .update_session_runtime(&session, &runtime)
        .expect("a closed boundary records nothing and succeeds");
    assert_eq!(
        header_runtime(&session),
        (
            "legacy".to_string(),
            "claude".to_string(),
            "gpt-old".to_string()
        )
    );
}

/// A builder whose command line passed `--provider beta --model gpt-beta
/// --thinking high` and whose environment selects `beta/gpt-beta`.
fn builder_with_beta_overrides(root: &Path) -> Builder {
    let mut builder = fixture_builder(root);
    let shared = builder.shared_mut();
    shared.overrides.model = "gpt-beta".into();
    shared.overrides.provider = "beta".into();
    shared.overrides.thinking = "high".into();
    shared
        .environment
        .insert("OTTO_MODEL".into(), "beta/gpt-beta".into());
    builder
}

#[test]
fn resolve_recorded_without_process_overrides_restores_the_recorded_model_and_effort() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder_with_beta_overrides(dir.path());
    let runtime = builder
        .resolve_recorded(
            &selection("alpha/gpt-alpha", "gpt-alpha", Some("low")),
            false,
        )
        .expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "alpha/gpt-alpha");
    assert_eq!(runtime.model, "gpt-alpha");
    assert_eq!(runtime.thinking, "low");

    let runtime = builder
        .resolve_recorded(&selection("alpha/gpt-alpha", "gpt-alpha", None), false)
        .expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "alpha/gpt-alpha");
    assert_eq!(
        runtime.thinking, "",
        "no recorded effort: the model default"
    );
}

#[test]
fn resolve_recorded_with_process_overrides_lets_the_command_line_win() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder_with_beta_overrides(dir.path());
    let runtime = builder
        .resolve_recorded(
            &selection("alpha/gpt-alpha", "gpt-alpha", Some("low")),
            true,
        )
        .expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "beta/gpt-beta");
    assert_eq!(runtime.thinking, "high");
}

#[test]
fn resolve_recorded_applies_the_recorded_effort_only_to_the_recorded_model() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    builder.shared_mut().overrides.model = "beta/gpt-beta".into();
    let runtime = builder
        .resolve_recorded(
            &selection("alpha/gpt-alpha", "gpt-alpha", Some("low")),
            true,
        )
        .expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "beta/gpt-beta");
    assert_eq!(runtime.thinking, "");

    let runtime = builder
        .resolve_recorded(&selection("beta/gpt-beta", "gpt-beta", Some("low")), true)
        .expect("resolve");
    assert_eq!(runtime.model_selector.to_string(), "beta/gpt-beta");
    assert_eq!(runtime.thinking, "low");
}

#[test]
fn recorded_selection_from_info_carries_the_runtime_and_a_recorded_effort() {
    let info = SessionInfo {
        profile: "alpha/gpt-alpha".into(),
        provider: "openai-compatible".into(),
        model: "gpt-alpha".into(),
        thinking: "high".into(),
        thinking_recorded: true,
        ..SessionInfo::default()
    };
    assert_eq!(
        RecordedSelection::from_info(&info),
        selection("alpha/gpt-alpha", "gpt-alpha", Some("high"))
    );

    let recorded_off = SessionInfo {
        thinking: String::new(),
        ..info.clone()
    };
    assert_eq!(
        RecordedSelection::from_info(&recorded_off),
        selection("alpha/gpt-alpha", "gpt-alpha", Some(""))
    );

    let unrecorded = SessionInfo {
        thinking: String::new(),
        thinking_recorded: false,
        ..info
    };
    assert_eq!(
        RecordedSelection::from_info(&unrecorded),
        selection("alpha/gpt-alpha", "gpt-alpha", None)
    );
}

#[test]
fn has_selector_accepts_only_a_provider_model_selector() {
    assert!(selection("alpha/gpt-alpha", "gpt-alpha", None).has_selector());
    assert!(!selection("legacy", "gpt-alpha", None).has_selector());
    assert!(!RecordedSelection::default().has_selector());
}

#[test]
fn session_defaults_use_the_profile_as_a_selector_only_when_it_parses() {
    assert_eq!(
        session_defaults(&metadata("beta/gpt-beta", "openai-compatible", "gpt-beta")),
        SessionDefaults {
            provider: "openai-compatible".into(),
            model: "gpt-beta".into(),
            model_selector: "beta/gpt-beta".into(),
        }
    );
    assert_eq!(
        session_defaults(&metadata("legacy", "openai-compatible", "gpt-beta")),
        SessionDefaults {
            provider: "openai-compatible".into(),
            model: "gpt-beta".into(),
            model_selector: String::new(),
        }
    );
}

fn assistant(text: &str) -> Message {
    Message {
        role: Role::Assistant,
        blocks: vec![Block::text(text)],
        finish_reason: Some(otto_core::model::FinishReason::Stop),
        created_at: Utc::now(),
        ..Message::default()
    }
}

/// The ids of the `message` entries of the session file at `path`, in file
/// order.
fn message_entry_ids(path: &str) -> Vec<String> {
    std::fs::read_to_string(path)
        .expect("session file")
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSON line"))
        .filter(|entry| entry["type"] == "message")
        .map(|entry| entry["id"].as_str().expect("entry id").to_owned())
        .collect()
}

#[tokio::test]
async fn fork_points_list_each_user_prompt_and_a_fork_records_its_origin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let runtime = crate::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    for message in [
        crate::fixtures::user("first"),
        assistant("one"),
        crate::fixtures::user("second"),
        assistant("two"),
    ] {
        session.append(message).await.expect("append");
    }
    let path = session.path();
    let ids = message_entry_ids(&path);
    assert_eq!(ids.len(), 4);

    let points = builder.session_fork_points(&path).expect("fork points");
    assert_eq!(
        points
            .iter()
            .map(|point| (point.entry_id.as_str(), point.prompt.as_str()))
            .collect::<Vec<_>>(),
        [(ids[0].as_str(), "first"), (ids[2].as_str(), "second")]
    );

    let forked = builder
        .fork_session_file(&path, Some(&ids[2]))
        .expect("fork");
    assert_eq!(
        forked.point.as_ref().map(|point| point.entry_id.as_str()),
        Some(ids[2].as_str())
    );
    let (handle, _) = builder
        .storage
        .sessions()
        .prepare(forked.path.to_str().expect("utf-8 path"), None)
        .expect("prepare fork")
        .activate()
        .expect("activate fork");
    let fork = SharedSession::new(handle);
    assert_eq!(
        fork.forked_from(),
        Some(ForkRecord {
            schema_version: FORK_SCHEMA_VERSION,
            source_session_id: session.header().id,
            source_entry_id: Some(ids[2].clone()),
            prompt: Some("second".into()),
            request_id: None,
        })
    );
    assert_eq!(
        fork.messages()
            .iter()
            .map(Message::text)
            .collect::<Vec<_>>(),
        ["first", "one"]
    );
    assert_eq!(session.forked_from(), None, "the source is not a fork");
    fork.close().expect("close fork");
    session.close().expect("close source");
}
