//! Unit tests of the shared fixtures: the workspace directories, the provider
//! registration guard, the offline configuration and environment, the
//! builder, the skill writer, the user message and the Seatbelt state.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use otto_core::model::{Block, BlockType, Role};
use otto_sandbox::info::{SandboxMode, SandboxNetwork, SandboxReason};

use super::*;
use crate::builder::{TEST_PROVIDERS, TEST_SCRIPTED_SUBAGENT_HOMES};

#[test]
fn the_shared_workspace_is_one_existing_absolute_directory() {
    let first = shared_workspace();
    assert!(Path::new(first).is_absolute(), "{first}");
    assert!(Path::new(first).is_dir(), "{first}");
    assert_eq!(shared_workspace(), first);
}

#[test]
fn a_workspace_directory_is_a_created_child_of_the_shared_workspace() {
    let path = workspace_dir("fixture-tests-child");
    assert_eq!(
        Path::new(&path),
        Path::new(shared_workspace()).join("fixture-tests-child")
    );
    assert!(Path::new(&path).is_dir(), "{path}");
}

fn registered_provider_homes() -> Vec<String> {
    TEST_PROVIDERS
        .lock()
        .unwrap()
        .iter()
        .map(|(home, _)| home.clone())
        .collect()
}

#[test]
fn a_provider_guard_removes_only_the_entries_of_its_own_home() {
    let kept_home = "/fixture-tests/guard/kept-home";
    let dropped_home = "/fixture-tests/guard/dropped-home";
    let provider = otto_subagent::doubles::FakeProvider::new();
    let kept = register_provider(kept_home, provider.clone());
    let dropped = register_provider(dropped_home, provider);
    TEST_SCRIPTED_SUBAGENT_HOMES
        .lock()
        .unwrap()
        .extend([kept_home.to_string(), dropped_home.to_string()]);

    drop(dropped);

    let providers = registered_provider_homes();
    assert!(providers.iter().any(|home| home == kept_home));
    assert!(!providers.iter().any(|home| home == dropped_home));
    let homes = TEST_SCRIPTED_SUBAGENT_HOMES.lock().unwrap().clone();
    assert!(homes.iter().any(|home| home == kept_home), "{homes:?}");
    assert!(!homes.iter().any(|home| home == dropped_home), "{homes:?}");

    drop(kept);

    assert!(
        !registered_provider_homes()
            .iter()
            .any(|home| home == kept_home)
    );
    let homes = TEST_SCRIPTED_SUBAGENT_HOMES.lock().unwrap().clone();
    assert!(!homes.iter().any(|home| home == kept_home), "{homes:?}");
}

#[test]
fn the_configuration_has_two_openai_compatible_providers_with_key_variables() {
    let config = config();
    assert_eq!(config.default_model, "alpha/gpt-alpha");
    assert_eq!(
        config
            .providers
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["alpha", "beta"]
    );
    for (name, model, key_env) in [
        ("alpha", "gpt-alpha", "ALPHA_KEY"),
        ("beta", "gpt-beta", "BETA_KEY"),
    ] {
        let entry = &config.providers[name];
        assert_eq!(entry.type_, "openai-compatible", "{name}");
        assert_eq!(entry.base_url, "https://gw.example.com/v1", "{name}");
        assert_eq!(entry.trusted_origins, ["https://gw.example.com"], "{name}");
        assert_eq!(entry.api_key_env, key_env, "{name}");
        assert_eq!(
            entry.models.keys().map(String::as_str).collect::<Vec<_>>(),
            [model],
            "{name}"
        );
    }
}

#[test]
fn the_environment_holds_exactly_the_two_provider_keys() {
    assert_eq!(
        environment(),
        HashMap::from([
            ("ALPHA_KEY".to_string(), "sk-alpha-secret".to_string()),
            ("BETA_KEY".to_string(), "sk-beta-secret".to_string()),
        ])
    );
}

#[test]
fn the_builder_resolves_the_default_provider_offline_with_its_overrides() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let builder = builder(root.path(), &sessions);

    assert_eq!(builder.overrides.shell_timeout, Duration::from_secs(30));
    assert_eq!(builder.overrides.max_output_bytes, 65536);
    assert_eq!(builder.sandbox_info.mode, SandboxMode::Off);
    assert_eq!(builder.sandbox_info.network, SandboxNetwork::Unconfined);
    assert!(!builder.sandbox_info.bash_available);
    assert_eq!(builder.sandbox_info.reason, SandboxReason::None);
    assert_eq!(builder.session_root, sessions);
    assert_eq!(builder.home, root.path().to_string_lossy());
    assert!(!builder.no_session);

    let runtime = initial_runtime(&builder);
    assert_eq!(runtime.provider_name, "alpha");
    assert_eq!(runtime.model, "gpt-alpha");
    assert_eq!(runtime.api_key_env, "ALPHA_KEY");
    assert_eq!(runtime.api_key, "sk-alpha-secret");
    assert_eq!(runtime.shell_timeout, Duration::from_secs(30));
    assert_eq!(runtime.max_output_bytes, 65536);
}

#[test]
fn a_written_skill_is_discovered_from_the_workspace_skill_root() {
    let root = tempfile::tempdir().unwrap();
    write_skill(root.path(), "fixture-skill", "Says hello", "Say hello.");

    assert_eq!(
        std::fs::read_to_string(root.path().join(".otto/skills/fixture-skill/SKILL.md")).unwrap(),
        "---\nname: fixture-skill\ndescription: Says hello\n---\nSay hello.\n"
    );
    let (catalog, warnings) = otto_skill::Catalog::discover(&otto_skill::roots(None, root.path()));
    assert!(warnings.is_empty(), "{warnings:?}");
    let skill = catalog.lookup("fixture-skill").expect("discovered skill");
    assert_eq!(skill.description, "Says hello");
    let body = otto_skill::load(skill).expect("skill body");
    assert!(body.contains("Say hello."), "{body}");
}

#[test]
fn a_user_message_holds_one_text_block_created_now() {
    let before = chrono::Utc::now();
    let message = user("hello there");
    let after = chrono::Utc::now();

    assert_eq!(message.role, Role::User);
    assert_eq!(
        message.blocks,
        [Block {
            block_type: BlockType::Text,
            text: "hello there".into(),
            ..Block::default()
        }]
    );
    assert!(
        before <= message.created_at && message.created_at <= after,
        "{}",
        message.created_at
    );
}

#[test]
fn a_seatbelt_state_offers_bash_with_the_given_network() {
    for (network, summary) in [
        (
            SandboxNetwork::Allowed,
            "seatbelt · workspace-write · network allowed",
        ),
        (
            SandboxNetwork::Denied,
            "seatbelt · workspace-write · network denied",
        ),
    ] {
        let info = seatbelt_info(network);
        assert_eq!(info.mode, SandboxMode::Seatbelt);
        assert_eq!(info.network, network);
        assert!(info.bash_available);
        assert_eq!(info.reason, SandboxReason::None);
        assert_eq!(info.summary(), summary);
    }
}

#[test]
fn a_registered_provider_is_found_under_its_home() {
    let home = "/fixture-tests/lookup-home";
    let provider: Arc<dyn otto_core::provider::Provider + Send + Sync> =
        otto_subagent::doubles::FakeProvider::new();
    let guard = register_provider(home, Arc::clone(&provider));
    let found = TEST_PROVIDERS
        .lock()
        .unwrap()
        .iter()
        .find(|(registered, _)| registered == home)
        .map(|(_, provider)| Arc::clone(provider))
        .expect("registered provider");
    assert!(Arc::ptr_eq(&found, &provider));
    drop(guard);
}
