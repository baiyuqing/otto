//! Tests of `apply`, `set_provider_value`, `replace_connection`,
//! `append_provider_header`, `validate_name` and `validate_provider_field`
//! through `preview_model_change_impl`.

use super::model_change_tests::{preview, updated_text, write_config};
use super::*;

/// A built-in Claude provider that has a model table but no
/// `[providers.claude]` header of its own.
const HEADERLESS_CLAUDE: &str = "default_model = \"claude/m\"\n\n[providers.claude.models.m]\n";

const LOCAL: &str = "default_model = \"local/big\"\n\n\
    [providers.local]\ntype = \"openai-compatible\"\nbase_url = \"https://example.test/v1\"\n\
    api_key_env = \"LOCAL_KEY\"\nmodels.\"big\" = {}\n";

/// The proposed file text, or the message of the configuration error.
fn preview_text(content: &str, change: &ModelChange) -> Result<String, String> {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write_config(dir.path(), content);
    preview(&path, change)
        .map(|preview| updated_text(&preview))
        .map_err(|error| match error {
            ModelChangeError::Native(NativeConfigError::Config(error)) => error.to_string(),
            other => panic!("expected a configuration error, got {other:?}"),
        })
}

fn field(provider: &str, field: ProviderField, value: &str) -> ModelChange {
    ModelChange::SetProviderField {
        provider: provider.into(),
        field,
        value: value.into(),
    }
}

#[test]
fn set_model_field_on_a_new_model_writes_the_field_value() {
    let updated = preview_text(
        LOCAL,
        &ModelChange::SetModelField {
            model: "local/new".into(),
            field: ModelField::Thinking,
            value: "high".into(),
        },
    );
    assert_eq!(
        updated,
        Ok(LOCAL.replace(
            "models.\"big\" = {}\n",
            "models.\"big\" = {}\nmodels.\"new\" = { thinking = \"high\" }\n"
        ))
    );
}

#[test]
fn clearing_a_provider_key_of_a_headerless_provider_leaves_the_file_unchanged() {
    let updated = preview_text(
        HEADERLESS_CLAUDE,
        &field("claude", ProviderField::WorkspaceIdEnv, ""),
    );
    assert_eq!(updated, Ok(HEADERLESS_CLAUDE.to_string()));
}

#[test]
fn a_header_appended_after_a_blank_line_gets_no_extra_separator() {
    let content = format!("{HEADERLESS_CLAUDE}\n");
    let updated = preview_text(
        &content,
        &field("claude", ProviderField::WorkspaceIdEnv, "CLAUDE_WORKSPACE"),
    );
    assert_eq!(
        updated,
        Ok(format!(
            "{content}[providers.claude]\nworkspace_id_env = \"CLAUDE_WORKSPACE\"\n"
        ))
    );
}

#[test]
fn set_provider_on_a_headerless_provider_appends_one_header_with_every_field() {
    let updated = preview_text(
        HEADERLESS_CLAUDE,
        &ModelChange::SetProvider {
            provider: "claude".into(),
            provider_type: ProviderType::Claude,
            base_url: Some("https://claude.example/v1".into()),
            api_key_env: Some("CLAUDE_TEST_KEY".into()),
            api_version: None,
            workspace_id_env: None,
        },
    )
    .expect("preview");
    let parsed = otto_config::parse(&updated).expect("parse");
    let provider = &parsed.providers["claude"];
    assert_eq!(provider.type_, "claude");
    assert_eq!(provider.base_url, "https://claude.example/v1");
    assert_eq!(provider.api_key_env, "CLAUDE_TEST_KEY");
    assert!(provider.models.contains_key("m"));
    let appended = updated
        .strip_prefix(&format!("{HEADERLESS_CLAUDE}\n[providers.claude]\n"))
        .unwrap_or_else(|| panic!("header not appended: {updated}"));
    let mut lines: Vec<&str> = appended.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "api_key_env = \"CLAUDE_TEST_KEY\"",
            "base_url = \"https://claude.example/v1\"",
            "type = \"claude\"",
        ]
    );
}

#[test]
fn provider_names_are_validated_before_the_provider_is_looked_up() {
    let message = "provider name \"bad.name\" may only contain ASCII letters, digits, '_' and '-'"
        .to_string();
    assert_eq!(
        preview_text(
            LOCAL,
            &ModelChange::RemoveProvider {
                provider: "bad.name".into()
            }
        ),
        Err(message.clone())
    );
    assert_eq!(
        preview_text(
            LOCAL,
            &field("bad.name", ProviderField::BaseUrl, "https://x.test/v1")
        ),
        Err(message)
    );
}

#[test]
fn api_version_must_be_a_ten_character_date() {
    let message = Err("api_version requires Claude and a YYYY-MM-DD API version".to_string());
    for value in ["20261021", "2026-10-2", "2026-10-211"] {
        assert_eq!(
            preview_text(
                HEADERLESS_CLAUDE,
                &field("claude", ProviderField::ApiVersion, value)
            ),
            message,
            "{value}"
        );
    }
}

#[test]
fn workspace_id_env_requires_claude_and_a_variable_name() {
    assert_eq!(
        preview_text(
            LOCAL,
            &field("local", ProviderField::WorkspaceIdEnv, "LOCAL_WS")
        ),
        Err("workspace_id_env requires Claude".to_string())
    );
    assert_eq!(
        preview_text(
            HEADERLESS_CLAUDE,
            &field("claude", ProviderField::WorkspaceIdEnv, "not a name")
        ),
        Err("invalid workspace_id_env: use an environment variable name".to_string())
    );
    let accepted = preview_text(
        HEADERLESS_CLAUDE,
        &field("claude", ProviderField::WorkspaceIdEnv, "CLAUDE_WS"),
    )
    .expect("claude accepts a variable name");
    let parsed = otto_config::parse(&accepted).expect("parse");
    assert_eq!(parsed.providers["claude"].workspace_id_env, "CLAUDE_WS");
}

#[test]
fn api_key_env_is_refused_only_for_chatgpt() {
    assert_eq!(
        preview_text(
            LOCAL,
            &field("local", ProviderField::ApiKeyEnv, "OTHER_KEY")
        ),
        Ok(LOCAL.replace("\"LOCAL_KEY\"", "\"OTHER_KEY\""))
    );
    assert_eq!(
        preview_text(
            LOCAL,
            &field("chatgpt", ProviderField::ApiKeyEnv, "OTHER_KEY")
        ),
        Err("chatgpt does not support base_url or api_key_env".to_string())
    );
}
