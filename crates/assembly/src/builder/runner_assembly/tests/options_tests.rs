//! The options a build gives the main agent, read back from the provider
//! request, the emitted events, the session and the runner accessors.

use super::*;
use otto_core::model::Role;
use otto_subagent::doubles::assistant_tool_call;

/// The request carries the runtime's model and thinking setting and the
/// session id as its prompt cache key.
#[tokio::test]
async fn a_turn_request_uses_the_runtime_model_thinking_and_session_cache_key() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let provider = answering("done");
    let _guard = crate::fixtures::register_provider(builder.home.clone(), provider.clone());
    let mut runtime = runtime(&builder);
    runtime.thinking = "high".into();
    let session = session(&builder, "session-options");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    run(&runner, "hello").await.expect("turn");

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, "gpt-alpha");
    assert_eq!(requests[0].thinking, "high");
    assert_eq!(requests[0].cache_key, "session-options");
    runner.close();
    session.close_resources().await;
}

/// Each provider operation of a turn gets an id from the process generator,
/// and the session records the capabilities with this build's version.
#[tokio::test]
async fn a_turn_uses_fresh_operation_ids_and_records_the_build_version() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let provider = answering("done");
    let _guard = crate::fixtures::register_provider(builder.home.clone(), provider.clone());
    let runtime = runtime(&builder);
    let session = session(&builder, "session-version");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    let events = run(&runner, "hello").await.expect("turn");

    let calls: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| match event {
            Event::ProviderApiCall {
                operation_id,
                provider,
                ..
            } => Some((operation_id.to_string(), provider.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(is_fresh_operation_id(&calls[0].0), "{calls:?}");
    assert_eq!(calls[0].1, "openai-compatible");
    let capabilities = session
        .observed_capabilities()
        .expect("the turn records capabilities");
    assert_eq!(
        capabilities.version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    runner.close();
    session.close_resources().await;
}

/// The image check accepts a PNG only for an image-capable provider type,
/// which the build takes from the runtime.
#[tokio::test]
async fn the_image_check_uses_the_runtime_provider_type() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-images");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let png = Block::image("iVBORw0KGgo=", "image/png");
    let result = runner.validate_images(&[png]);
    assert!(result.is_ok(), "{result:?}");
    runner.close();
    session.close_resources().await;
}

/// The context report shows the runtime's model and its hard input window.
#[tokio::test]
async fn the_context_report_uses_the_runtime_model_and_compaction_window() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let mut runtime = runtime(&builder);
    runtime.compaction.hard_input_window = 120_000;
    let session = session(&builder, "session-report");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let report = runner.context_report();
    assert_eq!(report.model, "gpt-alpha");
    assert_eq!(report.context_window, 120_000);
    runner.close();
    session.close_resources().await;
}

/// Two consecutive failed tool results stop the turn when the runtime's
/// progress policy allows only two.
#[tokio::test]
async fn the_runtime_progress_policy_stops_a_turn_of_failing_tool_calls() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_tool_call("call-1", "missing_tool", r#"{"n":1}"#, Usage::default()),
            assistant_tool_call("call-2", "missing_tool", r#"{"n":2}"#, Usage::default()),
            assistant_text("done", Usage::default()),
        ],
    );
    let _guard = crate::fixtures::register_provider(builder.home.clone(), provider.clone());
    let mut runtime = runtime(&builder);
    runtime.progress.repeated_calls = 0;
    runtime.progress.consecutive_failures = 2;
    let session = session(&builder, "session-progress");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let result = run(&runner, "use the tool").await;
    let Err(AgentError::NoProgress(stall)) = result else {
        panic!("expected a progress stop, got {:?}", result.map(|_| ()));
    };
    assert_eq!(
        stall,
        otto_core::progress::Stall {
            kind: otto_core::progress::StallKind::RepeatedFailure,
            tool: "missing_tool".into(),
            count: 2,
        }
    );
    assert_eq!(provider.requests().len(), 2);
    runner.close();
    session.close_resources().await;
}

/// The runner's steering handle is the one the agent accepts guidance
/// through: it is active while a turn waits on the provider.
#[tokio::test]
async fn the_runner_steering_handle_is_active_during_a_turn() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), Arc::new(Cancelled));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-steering");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    let steering = runner.steering();
    let cancel = CancellationToken::new();
    let observed = async {
        let active = tokio::time::timeout(Duration::from_secs(5), async {
            while steering.ticket().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok();
        if active {
            steering
                .submit("use the staging database")
                .expect("active run");
        }
        cancel.cancel();
        active
    };
    let mut sink = |_| {};
    let (result, active) = tokio::join!(runner.run("hello", &mut sink, &cancel), observed);

    assert!(active, "the runner's steering handle never became active");
    assert!(result.is_err());
    let notice = session
        .messages()
        .into_iter()
        .find(|message| message.context_type == "agent_steering")
        .expect("the dropped guidance is reported");
    assert_eq!(notice.role, Role::Context);
    assert!(
        notice.text().ends_with("\n\n> use the staging database"),
        "{}",
        notice.text()
    );
    runner.close();
    session.close_resources().await;
}

/// A build with no plugin package records no `otto.plugins` entry.
#[tokio::test]
async fn a_build_without_plugins_records_no_plugin_provenance() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("done"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-no-plugins");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    run(&runner, "hello").await.expect("turn");

    assert_eq!(session.handle().custom_data("otto.plugins"), None);
    runner.close();
    session.close_resources().await;
}

/// With no hook configured, a turn runs no session hooks, so the session's
/// hook state never records a `session_start` result.
#[tokio::test]
async fn a_build_without_hooks_runs_no_session_start_hook() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("done"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-no-hooks");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    run(&runner, "hello").await.expect("turn");

    assert!(session.hooks().start.get().is_none());
    assert!(
        !session
            .hooks()
            .starting
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    runner.close();
    session.close_resources().await;
}

/// Answers only once the turn is cancelled.
struct Cancelled;

#[async_trait::async_trait]
impl Provider for Cancelled {
    async fn complete(
        &self,
        _request: &Request,
        _emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        control.cancellation_token().cancelled().await;
        ProviderSettlement::failed(
            ProviderError::Cancelled,
            1,
            otto_core::model::EffectCertainty::Unknown,
        )
    }
}
