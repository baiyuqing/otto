//! Model rows, the effective thinking level of a model and the saved
//! per-model thinking level.

use super::*;
use crate::{MODEL_SWITCH_UNAVAILABLE, ModelSummary};

/// A controller whose `beta/gpt-beta` model entry configures thinking `high`.
async fn controller_with_beta_thinking(
    workspace: &Path,
    sessions: &Path,
    dynamic_content: bool,
) -> Controller {
    let mut builder = builder(workspace, sessions);
    builder
        .shared_mut()
        .config
        .providers
        .get_mut("beta")
        .expect("beta provider")
        .models
        .get_mut("gpt-beta")
        .expect("beta model")
        .thinking = "high".into();
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    Controller::new(builder, dynamic_content, session, runner, info)
}

#[tokio::test]
async fn model_rows_show_the_session_thinking_only_for_the_current_model() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller_with_beta_thinking(workspace.path(), sessions.path(), true).await;
    controller.set_thinking("low").await.unwrap();
    let summaries = controller.model_summaries();
    assert_eq!(
        summaries[..2],
        [
            ModelSummary {
                selector: "alpha/gpt-alpha".into(),
                provider: "alpha".into(),
                provider_type: "openai-compatible".into(),
                model_id: "gpt-alpha".into(),
                thinking: "low".into(),
            },
            ModelSummary {
                selector: "beta/gpt-beta".into(),
                provider: "beta".into(),
                provider_type: "openai-compatible".into(),
                model_id: "gpt-beta".into(),
                thinking: "high".into(),
            },
        ]
    );
    // The built-in presets that follow configure no thinking level.
    for summary in &summaries[2..] {
        assert_eq!(summary.thinking, "", "{summary:?}");
    }
}

#[tokio::test]
async fn the_effective_thinking_of_a_model_is_its_configured_level() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller_with_beta_thinking(workspace.path(), sessions.path(), true).await;
    assert_eq!(controller.model_effective_thinking("beta/gpt-beta"), "high");
    assert_eq!(controller.model_effective_thinking("alpha/gpt-alpha"), "");

    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let closed = controller_with_beta_thinking(workspace.path(), sessions.path(), false).await;
    assert_eq!(closed.model_effective_thinking("beta/gpt-beta"), "");
}

const CONFIG: &str = "default_model = \"alpha/gpt-alpha\"\n\
[providers.alpha]\n\
type = \"openai-compatible\"\n\
base_url = \"https://gw.example.com/v1\"\n\
api_key_env = \"ALPHA_KEY\"\n\
[providers.alpha.models.\"gpt-alpha\"]\n";

#[tokio::test]
async fn saving_the_model_thinking_writes_the_current_model_entry() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let path = controller.config_path().clone();
    std::fs::write(&path, CONFIG).unwrap();

    assert_eq!(
        controller.save_model_thinking("extreme"),
        Err("thinking must be one of unset, low, medium, high, xhigh, max".to_string())
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), CONFIG);

    controller.save_model_thinking("xhigh").unwrap();
    let saved = otto_config::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved.providers["alpha"].models["gpt-alpha"].thinking,
        "xhigh"
    );

    controller.close().unwrap();
    assert_eq!(
        controller.save_model_thinking("low"),
        Err(CLOSED.to_string())
    );
}

#[tokio::test]
async fn saving_the_model_thinking_is_refused_without_dynamic_content() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller_with_beta_thinking(workspace.path(), sessions.path(), false).await;
    let path = controller.config_path().clone();
    std::fs::write(&path, CONFIG).unwrap();
    assert_eq!(
        controller.save_model_thinking("high"),
        Err(MODEL_SWITCH_UNAVAILABLE.to_string())
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), CONFIG);
}
