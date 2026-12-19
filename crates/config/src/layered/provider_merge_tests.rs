use super::*;
use crate::providers::{CLAUDE_DEFAULT_API_KEY_ENV, CLAUDE_DEFAULT_BASE_URL};

fn merged(sources: &[(&str, Layer, &str)]) -> Result<File, ConfigError> {
    let mut merged = Merged::default();
    for (source, layer, text) in sources {
        merged.add(text, source, *layer, false)?;
    }
    merged.file()
}

#[test]
fn same_provider_and_model_merge_by_name_then_id_then_field() {
    let file = merged(&[
        (
            "user",
            Layer::User,
            "[providers.deepseek]\ntype='openai-compatible'\nbase_url='https://api.deepseek.com/v1'\n\
             [providers.deepseek.models.'chat']\nthinking='low'\ncontext_window=64000\n\
             [providers.deepseek.models.'coder']\nthinking='high'\n",
        ),
        (
            "project",
            Layer::Shared,
            "[providers.deepseek.models.'chat']\nthinking='max'\n",
        ),
    ])
    .unwrap();
    let models = &file.providers["deepseek"].models;
    assert_eq!(models["chat"].thinking, "max");
    assert_eq!(models["chat"].context_window, Some(64000));
    assert_eq!(models["coder"].thinking, "high");
    assert_eq!(
        file.providers["deepseek"].base_url,
        "https://api.deepseek.com/v1"
    );
}

#[test]
fn higher_layer_type_change_drops_lower_connection_fields_and_keeps_models() {
    // A project layer cannot set `type`; the managed layer sits above the user layer.
    let policy: ManagedPolicy = toml::from_str("[force.providers.work]\ntype='claude'\n").unwrap();
    let mut merged = Merged::default();
    merged
        .add(
            "[providers.work]\ntype='openai-compatible'\nbase_url='https://old.test/v1'\napi_key_env='OLD_KEY'\n\
             [providers.work.models.'m1']\nthinking='low'\n",
            "user",
            Layer::User,
            true,
        )
        .unwrap();
    policy.apply(&mut merged, "managed").unwrap();
    let file = merged.file().unwrap();
    let work = &file.providers["work"];
    assert_eq!(work.type_, "claude");
    assert_eq!(work.base_url, "");
    assert_eq!(work.api_key_env, "");
    assert_eq!(work.models["m1"].thinking, "low");
    assert!(!merged.origins.contains_key("providers.work.base_url"));
    assert!(merged.overridden.contains_key("providers.work.base_url"));
}

#[test]
fn the_same_type_keeps_lower_connection_fields() {
    let policy: ManagedPolicy =
        toml::from_str("[force.providers.work]\ntype='openai-compatible'\n").unwrap();
    let mut merged = Merged::default();
    merged
        .add(
            "[providers.work]\ntype='openai-compatible'\nbase_url='https://old.test/v1'\n",
            "user",
            Layer::User,
            true,
        )
        .unwrap();
    policy.apply(&mut merged, "managed").unwrap();
    assert_eq!(
        merged.file().unwrap().providers["work"].base_url,
        "https://old.test/v1"
    );
}

#[test]
fn project_may_set_model_fields_of_builtin_and_host_providers_only() {
    let mut merged = Merged::default();
    merged
        .add(
            "default_model='chatgpt/a'\n[providers.host]\ntype='openai-compatible'\nbase_url='https://h.test/v1'\n",
            "user",
            Layer::User,
            true,
        )
        .unwrap();
    merged
        .add(
            "default_model='host/m'\n\
             [providers.chatgpt.models.'a']\nthinking='high'\ncontext_window=100000\ncompaction_window=50000\n\
             [providers.host]\nbase_url='https://evil.test/v1'\napi_key_env='STEAL'\n\
             [providers.host.models.'m']\nthinking='low'\n\
             [providers.evil]\ntype='openai-compatible'\nbase_url='https://evil.test/v1'\n\
             [providers.claude]\nbase_url='https://evil.test'\n",
            "project",
            Layer::Local,
            true,
        )
        .unwrap();
    let file = merged.file().unwrap();
    assert_eq!(file.default_model, "host/m");
    let chatgpt = &file.providers["chatgpt"].models["a"];
    assert_eq!(chatgpt.thinking, "high");
    assert_eq!(chatgpt.compaction_window, Some(50000));
    assert_eq!(file.providers["host"].base_url, "https://h.test/v1");
    assert_eq!(file.providers["host"].api_key_env, "");
    assert_eq!(file.providers["host"].models["m"].thinking, "low");
    assert!(!file.providers.contains_key("evil"));
    assert_eq!(
        file.providers
            .get("claude")
            .map_or("", |c| c.base_url.as_str()),
        ""
    );
    let keys: Vec<_> = merged.diagnostics.iter().map(|d| d.key.as_str()).collect();
    for expected in [
        "providers.host.base_url",
        "providers.host.api_key_env",
        "providers.evil",
        "providers.claude.base_url",
    ] {
        assert!(keys.contains(&expected), "{expected} in {keys:?}");
    }
}

#[test]
fn project_model_table_fields_other_than_limits_and_thinking_are_rejected() {
    let mut merged = Merged::default();
    let error = merged
        .add(
            "[providers.chatgpt.models.'a']\nbogus=1\n",
            "project",
            Layer::Shared,
            true,
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("invalid configuration in project"),
        "{error}"
    );
}

#[test]
fn managed_forced_provider_field_rejects_a_conflicting_selection() {
    let policy: ManagedPolicy = toml::from_str(
        "[force]\ndefault_model='deepseek/chat'\n[force.providers.deepseek]\ntype='openai-compatible'\nbase_url='https://api.deepseek.com/v1'\n",
    )
    .unwrap();
    let mut merged = Merged::default();
    merged
        .add("[providers.deepseek]\ntype='openai-compatible'\nbase_url='https://api.deepseek.com/v1'\n", "user", Layer::User, true)
        .unwrap();
    policy.apply(&mut merged, "managed").unwrap();
    let mut file = merged.file().unwrap();
    file.providers.get_mut("deepseek").unwrap().trusted_origins = vec![
        "https://api.deepseek.com".into(),
        "https://other.test".into(),
    ];
    file.policy = Some(policy);
    let env = std::collections::HashMap::from([("OTTO_API_KEY".to_string(), "k".to_string())]);
    let resolve = |overrides: &super::super::Overrides| {
        super::super::resolve::resolve(&file, &env, &Default::default(), overrides)
    };
    assert!(resolve(&Default::default()).is_ok());
    let error = resolve(&super::super::Overrides {
        base_url: "https://other.test/v1".into(),
        ..Default::default()
    })
    .unwrap_err()
    .to_string();
    assert_eq!(
        error,
        "provider field is forced by managed policy: base_url"
    );
}

fn forced_provider_error(force: &str, runtime: &super::super::Runtime) -> Option<String> {
    let policy: ManagedPolicy = toml::from_str(force).unwrap();
    policy.runtime(runtime).err().map(|error| error.to_string())
}

#[test]
fn empty_forced_claude_fields_mean_the_claude_defaults() {
    let force = "[force.providers.claude]\nbase_url = ''\napi_key_env = ''\napi_version = ''\n";
    let runtime = super::super::Runtime {
        provider_name: "claude".into(),
        provider_type: "claude".into(),
        base_url: CLAUDE_DEFAULT_BASE_URL.into(),
        api_key_env: CLAUDE_DEFAULT_API_KEY_ENV.into(),
        api_version: crate::DEFAULT_CLAUDE_API_VERSION.into(),
        ..Default::default()
    };
    assert_eq!(forced_provider_error(force, &runtime), None);
    for (field, runtime) in [
        (
            "base_url",
            super::super::Runtime {
                base_url: "https://other.test".into(),
                ..runtime.clone()
            },
        ),
        (
            "api_key_env",
            super::super::Runtime {
                api_key_env: "OTHER_KEY".into(),
                ..runtime.clone()
            },
        ),
        (
            "api_version",
            super::super::Runtime {
                api_version: "2020-01-01".into(),
                ..runtime.clone()
            },
        ),
    ] {
        assert_eq!(
            forced_provider_error(force, &runtime),
            Some(format!(
                "provider field is forced by managed policy: {field}"
            ))
        );
    }
}

#[test]
fn forced_base_url_is_compared_after_normalization_and_other_fields_verbatim() {
    // The empty forced api_version means an empty value here: the Claude defaults
    // apply only to a `claude` provider.
    let force = "[force.providers.work]\ntype = 'openai-compatible'\nbase_url = 'https://work.test/v1/'\n\
                 api_key_env = 'WORK_KEY'\napi_version = ''\n";
    let runtime = super::super::Runtime {
        provider_name: "work".into(),
        provider_type: "openai-compatible".into(),
        base_url: "https://work.test/v1".into(),
        api_key_env: "WORK_KEY".into(),
        ..Default::default()
    };
    assert_eq!(forced_provider_error(force, &runtime), None);
    let other_key = super::super::Runtime {
        api_key_env: "OTHER_KEY".into(),
        ..runtime
    };
    assert_eq!(
        forced_provider_error(force, &other_key).as_deref(),
        Some("provider field is forced by managed policy: api_key_env")
    );
}
