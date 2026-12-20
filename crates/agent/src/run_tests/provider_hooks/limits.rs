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
        crate::overflow::HOOK_REQUEST_TOO_LARGE_MESSAGE
    );
    assert!(agent.provider().requests().is_empty());
    assert_eq!(hooks.data("before_provider_call").len(), 1);
    assert_eq!(provider_request_records(agent.session()).len(), 1);
}

fn small_windows(auto: bool) -> CompactionSettings {
    CompactionSettings {
        auto,
        hard_input_window: 2_000,
        working_window: 1_800,
        reserve_tokens: 100,
        keep_recent_tokens: 100,
    }
}

#[tokio::test]
async fn a_hook_change_is_not_size_checked_when_automatic_compaction_is_off() {
    let hooks = Arc::new(ProviderHooks::answering(|_| {
        Ok(HookResponse {
            context: Some("x".repeat(12_000)),
            ..HookResponse::default()
        })
    }));
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        TurnRecordingSession::default(),
        Options {
            hooks: Some(hooks.clone()),
            compaction: small_windows(false),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("without automatic compaction the provider sizes the request");
    assert_eq!(agent.provider().requests().len(), 1);
    assert_eq!(provider_request_records(agent.session()).len(), 1);
}

#[tokio::test]
async fn an_unchanged_request_over_the_hard_limit_is_not_refused_by_the_hook_check() {
    // The last response reported 10 input tokens, so the usage-anchored
    // estimate stays under the soft trigger and nothing is compacted, while
    // the unanchored estimate of the same request is above the hard trigger.
    let session = TurnRecordingSession::default();
    for message in [
        Message {
            id: "u0".into(),
            role: Role::User,
            blocks: vec![Block::text("y".repeat(12_000))],
            ..Message::default()
        },
        Message {
            id: "a0".into(),
            role: Role::Assistant,
            blocks: vec![Block::text("ok")],
            usage: Some(Usage {
                input_tokens: 10,
                ..Usage::default()
            }),
            ..Message::default()
        },
    ] {
        session.append(message).await.expect("append");
    }
    let hooks = Arc::new(ProviderHooks::answering(|_| Ok(HookResponse::default())));
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        session,
        Options {
            hooks: Some(hooks.clone()),
            compaction: small_windows(true),
            ..options()
        },
    );
    agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("the hook changed nothing");
    let requests = agent.provider().requests();
    assert_eq!(requests.len(), 1);
    assert!(otto_context_estimate::estimate_unanchored_request(&requests[0]) > 1_900);
    assert_eq!(hooks.data("before_provider_call").len(), 1);
    assert!(provider_request_records(agent.session()).is_empty());
}

/// The `before_provider_call` data for a turn whose prompt is `prompt_bytes`
/// ASCII bytes, without the `turn_id` the hook runner adds afterwards.
async fn before_payload(prompt_bytes: usize) -> Value {
    let hooks = Arc::new(ProviderHooks::answering(|_| Ok(HookResponse::default())));
    let agent = hooked_agent(
        &hooks,
        vec![Turn::text("ok")],
        TurnRecordingSession::default(),
    );
    agent
        .run(
            &"z".repeat(prompt_bytes),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .expect("run");
    let mut data = hooks.data("before_provider_call")[0].clone();
    data.as_object_mut()
        .expect("object payload")
        .remove("turn_id");
    data
}

fn encoded_len(value: &Value) -> usize {
    serde_json::to_vec(value).expect("payload encodes").len()
}

#[tokio::test]
async fn the_payload_keeps_its_messages_up_to_the_input_cap_minus_the_envelope_reserve() {
    // 1 MiB hook input cap minus the 16 KiB envelope reserve.
    const LIMIT: usize = (1 << 20) - (16 << 10);
    let probe = before_payload(1_000).await;
    assert!(probe.get("messages").is_some());
    let at_limit = 1_000 + (LIMIT - encoded_len(&probe));

    let data = before_payload(at_limit).await;
    assert_eq!(encoded_len(&data), LIMIT);
    assert!(
        data.get("messages").is_some(),
        "a payload at the limit is kept"
    );
    assert!(data.get("request_omitted").is_none());

    let data = before_payload(at_limit + 1).await;
    assert_eq!(data["request_omitted"], "size");
    assert!(data.get("messages").is_none());
}
