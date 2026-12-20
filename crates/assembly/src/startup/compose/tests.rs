//! `initial_runtime`, `startup_runtime` and `open_memory` over the fixture
//! builder: providers `alpha` (`alpha/gpt-alpha`, the default, key
//! `ALPHA_KEY=sk-alpha-secret`) and `beta` (`beta/gpt-beta`, key `BETA_KEY`).

use super::*;
use crate::builder::RecordedSelection;
use otto_redact::redactor::REDACTION_MARKER;
use otto_transcript::RuntimeMetadata;

const NO_MODEL: &str =
    "no model configured; run `otto setup` to create one, or pass --model <provider>/<model_id>";

struct Fixture {
    _workspace: tempfile::TempDir,
    _sessions: tempfile::TempDir,
    builder: Builder,
}

fn fixture() -> Fixture {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let canonical = canonical_directory(workspace.path()).expect("canonical workspace");
    let builder = crate::fixtures::builder(&canonical, sessions.path());
    Fixture {
        _workspace: workspace,
        _sessions: sessions,
        builder,
    }
}

fn recorded(profile: &str) -> RecordedSelection {
    RecordedSelection {
        runtime: RuntimeMetadata {
            profile: profile.to_string(),
            provider: "openai-compatible".to_string(),
            model: String::new(),
        },
        thinking: None,
    }
}

#[track_caller]
fn assert_selected(runtime: &Runtime, selector: &str, model: &str, key_env: &str, key: &str) {
    assert_eq!(runtime.model_selector.to_string(), selector);
    assert_eq!(runtime.model, model);
    assert_eq!(runtime.provider_type, "openai-compatible");
    assert_eq!(runtime.api_key_env, key_env);
    assert_eq!(runtime.api_key, key);
}

// ---- initial_runtime ----

#[test]
fn initial_runtime_resolves_the_configured_default_model() {
    let fixture = fixture();
    let runtime = initial_runtime(&fixture.builder).expect("runtime");
    assert_selected(
        &runtime,
        "alpha/gpt-alpha",
        "gpt-alpha",
        "ALPHA_KEY",
        "sk-alpha-secret",
    );
    assert_eq!(runtime.provider_name, "alpha");
}

#[test]
fn initial_runtime_without_a_model_points_at_otto_setup() {
    let mut fixture = fixture();
    fixture.builder.shared_mut().config.default_model.clear();
    assert_eq!(initial_runtime(&fixture.builder), Err(NO_MODEL.to_string()));
}

/// Errors other than a missing model keep their own text, redacted by the
/// boundary.
#[test]
fn initial_runtime_returns_other_errors_redacted() {
    let mut fixture = fixture();
    fixture.builder.shared_mut().overrides.provider = "alpha".to_string();
    assert_eq!(
        initial_runtime(&fixture.builder),
        Err("--provider requires --model: use --model <provider>/<model_id>".to_string())
    );

    let mut fixture = self::fixture();
    fixture.builder.shared_mut().overrides.model = "sk-alpha-secret".to_string();
    assert_eq!(
        initial_runtime(&fixture.builder),
        Err(format!(
            "model \"{REDACTION_MARKER}\" has no provider: use --model <provider>/{REDACTION_MARKER}"
        ))
    );
}

#[test]
fn initial_runtime_errors_are_empty_behind_a_closed_boundary() {
    let mut fixture = fixture();
    fixture.builder.shared_mut().overrides.provider = "alpha".to_string();
    fixture.builder.sandbox_secrets_complete = false;
    assert_eq!(initial_runtime(&fixture.builder), Err(String::new()));
}

// ---- startup_runtime ----

#[test]
fn startup_runtime_without_a_recorded_selector_is_the_initial_runtime() {
    let fixture = fixture();
    let (runtime, warning) = startup_runtime(&fixture.builder, None).expect("runtime");
    assert_selected(
        &runtime,
        "alpha/gpt-alpha",
        "gpt-alpha",
        "ALPHA_KEY",
        "sk-alpha-secret",
    );
    assert_eq!(warning, None);

    let no_selector = recorded("legacy-profile");
    let (runtime, warning) =
        startup_runtime(&fixture.builder, Some(&no_selector)).expect("runtime");
    assert_selected(
        &runtime,
        "alpha/gpt-alpha",
        "gpt-alpha",
        "ALPHA_KEY",
        "sk-alpha-secret",
    );
    assert_eq!(warning, None);
}

#[test]
fn startup_runtime_resumes_the_recorded_selection() {
    let fixture = fixture();
    let beta = recorded("beta/gpt-beta");
    let (runtime, warning) = startup_runtime(&fixture.builder, Some(&beta)).expect("runtime");
    assert_selected(
        &runtime,
        "beta/gpt-beta",
        "gpt-beta",
        "BETA_KEY",
        "sk-beta-secret",
    );
    assert_eq!(warning, None);
}

#[test]
fn startup_runtime_falls_back_with_a_warning_when_the_recorded_model_is_gone() {
    let fixture = fixture();
    let gone = recorded("gone/model");
    let (runtime, warning) = startup_runtime(&fixture.builder, Some(&gone)).expect("runtime");
    assert_selected(
        &runtime,
        "alpha/gpt-alpha",
        "gpt-alpha",
        "ALPHA_KEY",
        "sk-alpha-secret",
    );
    assert_eq!(
        warning.as_deref(),
        Some(
            "session model gone/model is unavailable \
             (unknown provider \"gone\" in model selector \"gone/model\"); using alpha/gpt-alpha"
        )
    );
}

#[test]
fn startup_runtime_reports_the_initial_error_when_the_fallback_fails_too() {
    let mut fixture = fixture();
    fixture.builder.shared_mut().config.default_model.clear();
    let gone = recorded("gone/model");
    assert_eq!(
        startup_runtime(&fixture.builder, Some(&gone)),
        Err(NO_MODEL.to_string())
    );
}

// ---- open_memory ----

fn memory(enabled: bool, backend: &str) -> MemoryRuntime {
    MemoryRuntime {
        enabled,
        backend: backend.to_string(),
        required: true,
        recall_tokens: 900,
        max_results: 7,
        require_encryption: true,
        workspace_ids: HashMap::new(),
    }
}

#[test]
fn open_memory_selects_the_plugin_backend_and_the_workspace_scope() {
    let mut fixture = fixture();
    let config = memory(true, "plugin:fixture-memory");
    open_memory(&mut fixture.builder, &config, true).expect("open memory");

    let builder = &fixture.builder;
    let plugin = builder.memory.plugin.as_ref().expect("plugin selection");
    assert_eq!(plugin.package, "fixture-memory");
    assert!(plugin.required);
    assert!(plugin.require_encryption);
    assert!(builder.memory.usable);
    assert_eq!(builder.memory.recall_limit, 7);
    assert_eq!(builder.memory.recall_token_budget, 900);
    let expected_scope = crate::wiring::workspace_memory_scope(&config, &builder.workspace_path)
        .expect("workspace scope");
    assert_ne!(expected_scope, otto_memory::Scope::default());
    assert_eq!(builder.workspace_scope, expected_scope);
}

/// Without dynamic content, or with memory disabled, no source is selected;
/// the recall limits are still set.
#[test]
fn open_memory_selects_nothing_behind_a_closed_boundary_or_when_disabled() {
    for (enabled, dynamic_content) in [(true, false), (false, true), (false, false)] {
        let mut fixture = fixture();
        let config = memory(enabled, "plugin:fixture-memory");
        open_memory(&mut fixture.builder, &config, dynamic_content).expect("open memory");

        let builder = &fixture.builder;
        assert!(
            builder.memory.plugin.is_none(),
            "enabled {enabled}, dynamic {dynamic_content}"
        );
        assert!(!builder.memory.usable);
        assert_eq!(builder.workspace_scope, otto_memory::Scope::default());
        assert_eq!(builder.memory.recall_limit, 7);
        assert_eq!(builder.memory.recall_token_budget, 900);
    }
}

#[test]
fn open_memory_without_a_backend_sets_the_scope_but_no_source() {
    let mut fixture = fixture();
    let config = memory(true, "");
    open_memory(&mut fixture.builder, &config, true).expect("open memory");

    let builder = &fixture.builder;
    assert!(builder.memory.plugin.is_none());
    assert!(!builder.memory.usable);
    assert_ne!(builder.workspace_scope, otto_memory::Scope::default());
    assert_eq!(builder.memory.recall_limit, 7);
}
