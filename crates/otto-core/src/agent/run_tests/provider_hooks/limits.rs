use super::*;

#[tokio::test]
async fn a_hook_cannot_expand_a_request_past_the_hard_input_limit() {
    let hooks = Arc::new(ProviderHooks::answering(|_| {
        Ok(HookResponse {
            context: Some("x".repeat(12_000)),
            ..HookResponse::default()
        })
    }));
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("unused")]),
        EchoExecutor::default(),
        TurnRecordingSession::default(),
        Options {
            hooks: Some(hooks.clone()),
            compaction: CompactionSettings {
                auto: true,
                hard_input_window: 2_000,
                working_window: 1_800,
                reserve_tokens: 100,
                keep_recent_tokens: 100,
            },
            ..options()
        },
    );

    let error = agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("oversized hooked request must not be sent");

    assert_eq!(
        error.to_string(),
        crate::agent::overflow::HOOK_REQUEST_TOO_LARGE_MESSAGE
    );
    assert!(agent.provider().requests().is_empty());
    assert_eq!(hooks.data("before_provider_call").len(), 1);
    assert_eq!(provider_request_records(agent.session()).len(), 1);
}
