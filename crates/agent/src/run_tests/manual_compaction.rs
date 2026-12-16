//! Run-loop tests: manual and remote compaction, checkpoints and task-registry close.

use super::*;

#[tokio::test]
async fn prefix_summary_preserves_the_ordinary_request_but_not_the_retained_turn() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        seeded_session().await,
        Options {
            cache_key: "example-route".into(),
            compaction: tight_compaction(),
            ..options()
        },
    );
    let ordinary = agent
        .build_normal_provider_request(&Default::default(), "")
        .request;
    agent
        .compact("focus on tests", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("compact");
    let request = &agent.provider().requests()[0];
    assert_eq!(request.system_prompt, ordinary.system_prompt);
    assert_eq!(request.cache_key, ordinary.cache_key);
    assert_eq!(request.tools, ordinary.tools);
    assert_eq!(request.messages.len(), 5);
    assert_eq!(request.messages[..4], ordinary.messages[..4]);
    assert_eq!(request.cache_boundaries, [4]);
    assert!(request.messages[4].text().contains("focus on tests"));
    let after = agent.session().model_messages();
    assert_eq!(after[1..], ordinary.messages[4..]);
    assert!(!after[0].text().contains("focus on tests"));
}

#[tokio::test]
async fn prefix_summary_rejects_tool_calls_without_appending_a_checkpoint() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::tool_call("unexpected", "{}")]),
        EchoExecutor::default(),
        seeded_session().await,
        Options {
            compaction: tight_compaction(),
            ..options()
        },
    );
    assert!(
        agent
            .compact("", &mut |_| {}, &CancellationToken::new())
            .await
            .is_err()
    );
    assert_eq!(agent.provider().requests().len(), 1);
    assert!(!agent.provider().requests()[0].tools.is_empty());
    assert!(agent.session().latest_compaction().is_none());
}

// -- manual compaction -----------------------------------------------------

#[tokio::test]
async fn a_manual_compaction_persists_the_summary_and_emits_the_plan_first() {
    let mut turn = Turn::summary(&structured_summary());
    turn.events.push(StreamEvent::Retry {
        attempt: 2,
        max_attempts: 4,
        delay: std::time::Duration::from_secs(1),
        reason: "connection interrupted".into(),
        interrupted_output: false,
    });
    let provider = FakeProvider::new(vec![turn]);
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let result = agent
        .compact(
            "focus on the parser",
            &mut |event| sink.lock().expect("e").push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("compact");

    assert!(!result.checkpoint_id.is_empty());
    assert!(!result.noop);
    assert!(result.usage_present);
    assert_eq!(result.usage.output_tokens, 7);
    assert_eq!(
        names(&collect(&events)),
        [
            "compaction_started",
            "compaction_planned",
            "provider_retry",
            "provider_api_call",
            "compaction_completed"
        ]
    );
    let latest = agent.session().latest_compaction().expect("a checkpoint");
    assert!(latest.summary.contains("## Goal"));
    assert!(
        agent.provider().summary_requests()[0]
            .system_prompt
            .contains("focus on the parser"),
        "the focus was not added to the prompt"
    );
}

#[tokio::test]
async fn remote_compaction_persists_opaque_state_and_reuses_only_the_new_tail() {
    let provider = FakeProvider::new(vec![
        Turn::remote_compaction("compact-1", "opaque-secret"),
        Turn::text("continued"),
    ])
    .with_remote_compaction();
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session_with_echo_capabilities().await,
        options(),
    );
    let mut events = Vec::new();
    let result = agent
        .compact(
            "",
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("remote compact");

    assert_eq!(result.checkpoint_id, "compact-1");
    assert_eq!(result.tokens_before, Some(50));
    assert_eq!(result.estimated_tokens_after, None);
    assert!(result.usage_present);
    assert!(result.cached_input_tokens_present);
    let checkpoint = agent.session().remote_compaction().expect("checkpoint");
    assert_eq!(checkpoint.provider, "fake");
    assert_eq!(checkpoint.encrypted_content, "opaque-secret");
    assert!(agent.session().post_remote_compaction_messages().is_empty());
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ProviderApiCall {
            kind: crate::ProviderOperationKind::RemoteCompaction,
            attempts: 1,
            ..
        }
    )));

    agent
        .run("next", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("continued turn");
    let requests = agent.provider().requests();
    assert!(requests[0].request_remote_compaction);
    assert!(requests[0].remote_compaction.is_none());
    assert_eq!(requests[1].remote_compaction, Some(checkpoint));
    assert!(!requests[1].request_remote_compaction);
    assert_eq!(requests[1].messages.len(), 1);
    assert_eq!(requests[1].messages[0].text(), "next");
}

#[tokio::test]
async fn remote_compaction_accepts_a_streamed_reasoning_summary() {
    let provider = FakeProvider::new(vec![
        Turn::remote_compaction("compact-1", "opaque").with_events(vec![
            StreamEvent::ReasoningDelta {
                text: "thinking".into(),
            },
        ]),
    ])
    .with_remote_compaction();
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session_with_echo_capabilities().await,
        options(),
    );

    let result = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("remote compact");

    assert_eq!(result.checkpoint_id, "compact-1");
    assert!(agent.session().remote_compaction().is_some());
}

#[tokio::test]
async fn a_remote_tail_usage_anchors_the_estimate_after_an_older_local_checkpoint() {
    let session = seeded_session_with_echo_capabilities().await;
    session
        .append_compaction(otto_transcript::CompactionCheckpoint {
            summary: "local summary".into(),
            first_kept_entry_id: "u2".into(),
            created_at: clock(),
            ..otto_transcript::CompactionCheckpoint::default()
        })
        .await
        .expect("local checkpoint");
    for (id, role) in [("u3", Role::User), ("a3", Role::Assistant)] {
        session
            .append(Message {
                id: id.into(),
                role,
                blocks: vec![Block::text("z")],
                ..Message::default()
            })
            .await
            .expect("append");
    }
    session
        .append_remote_compaction(RemoteCompaction {
            provider: "fake".into(),
            id: "compact-1".into(),
            encrypted_content: "opaque".into(),
        })
        .await
        .expect("remote checkpoint");
    session
        .append(Message {
            id: "u4".into(),
            role: Role::User,
            blocks: vec![Block::text("q")],
            ..Message::default()
        })
        .await
        .expect("append");
    session
        .append(Message {
            id: "a4".into(),
            role: Role::Assistant,
            blocks: vec![Block::text("a")],
            usage: Some(Usage {
                input_tokens: 200_000,
                output_tokens: 1,
                cached_input_tokens: 0,
                ..Default::default()
            }),
            ..Message::default()
        })
        .await
        .expect("append");
    let provider = FakeProvider::new(vec![
        Turn::remote_compaction("compact-2", "opaque-2"),
        Turn::text("ok"),
    ])
    .with_remote_compaction();
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        session,
        Options {
            compaction: CompactionSettings {
                auto: true,
                hard_input_window: 1_000_000,
                working_window: 100_000,
                reserve_tokens: 16_384,
                keep_recent_tokens: 20_000,
            },
            ..options()
        },
    );

    // Only the first request matters here: the compacted turn's later
    // ordinary request has an empty tail.
    let _ = agent
        .run("next", &mut |_| {}, &CancellationToken::new())
        .await;

    // The reported 200,000 input tokens cross the soft trigger, so the turn
    // compacts before its ordinary request.
    assert!(agent.provider().requests()[0].request_remote_compaction);
}

#[tokio::test]
async fn a_manual_compaction_with_nothing_to_compact_is_a_bounded_no_op() {
    let provider = FakeProvider::new(Vec::new());
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let result = agent
        .compact(
            "",
            &mut |event| sink.lock().expect("e").push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("a no-op is not an error");
    assert!(result.noop);
    assert!(result.checkpoint_id.is_empty());
    assert_eq!(
        names(&collect(&events)),
        ["compaction_started", "compaction_completed"]
    );
    assert!(agent.provider().requests().is_empty());
}

#[tokio::test]
async fn a_summary_response_that_streams_past_its_bound_is_rejected() {
    let provider = FakeProvider::new(vec![Turn::summary(&structured_summary()).with_events(
        vec![StreamEvent::TextDelta {
            text: "x".repeat(200_000),
        }],
    )]);
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let error = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("the stream is rejected");
    assert_eq!(
        error.to_string(),
        "invalid compaction summary: streamed response exceeded its bound or attempted a tool call"
    );
    assert!(agent.session().latest_compaction().is_none());
}

#[tokio::test]
async fn a_summary_missing_a_heading_is_rejected_before_the_append() {
    let provider = FakeProvider::new(vec![Turn::summary("## Goal\nonly one heading")]);
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let error = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("the summary is rejected");
    assert!(
        error.is_invalid_compaction_summary(),
        "unexpected error: {error}"
    );
    assert!(agent.session().latest_compaction().is_none());
}

#[tokio::test]
async fn summarized_user_messages_are_carried_verbatim_across_compactions() {
    async fn exchange(session: &MemorySession, index: usize, text: &str) {
        for (id, role, text) in [
            (format!("u{index}"), Role::User, text),
            (format!("a{index}"), Role::Assistant, "ok"),
        ] {
            session
                .append(Message {
                    id,
                    role,
                    blocks: vec![Block::text(text)],
                    ..Message::default()
                })
                .await
                .expect("append");
        }
    }

    let session = MemorySession::new();
    exchange(&session, 0, "gpt-5.6 returns HTTP 400").await;
    exchange(&session, 1, "second").await;
    exchange(&session, 2, "third").await;
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::summary(&structured_summary()),
            Turn::summary(&structured_summary()),
        ]),
        EchoExecutor::default(),
        session,
        options(),
    );
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("first compaction");
    exchange(agent.session(), 3, "fourth").await;
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("second compaction");

    let summary = agent
        .session()
        .latest_compaction()
        .expect("a checkpoint")
        .summary;
    assert!(
        summary.ends_with(
            "\n\n<user-messages>\n\"gpt-5.6 returns HTTP 400\"\n\"second\"\n\"third\"\n</user-messages>"
        ),
        "{summary}"
    );
    let second_request = agent.provider().summary_requests()[1].messages[0].text();
    assert!(
        !second_request.contains("gpt-5.6 returns HTTP 400")
            && !second_request.contains("user-messages"),
        "the carried block reached the summarizer: {second_request}"
    );
}

async fn session_with_preview_tool_result() -> MemorySession {
    let session = MemorySession::new();
    for message in [
        Message {
            id: "u0".into(),
            role: Role::User,
            blocks: vec![Block::text("inspect")],
            ..Message::default()
        },
        Message {
            id: "a0".into(),
            role: Role::Assistant,
            blocks: vec![Block {
                block_type: BlockType::ToolCall,
                tool_call_id: "call-0".into(),
                tool_name: "echo".into(),
                arguments: Some(raw(r#"{"value":1}"#)),
                ..Block::default()
            }],
            ..Message::default()
        },
        Message {
            id: "t0".into(),
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                tool_call_id: "call-0".into(),
                tool_name: "echo".into(),
                text: "stored preview".into(),
                ..Block::default()
            }],
            ..Message::default()
        },
        Message {
            id: "a1".into(),
            role: Role::Assistant,
            blocks: vec![Block::text("noted")],
            ..Message::default()
        },
        Message {
            id: "u1".into(),
            role: Role::User,
            blocks: vec![Block::text("continue")],
            ..Message::default()
        },
        Message {
            id: "a2".into(),
            role: Role::Assistant,
            blocks: vec![Block::text("continuing")],
            ..Message::default()
        },
    ] {
        session.append(message).await.expect("append");
    }
    session
}

fn tool_result_overlay() -> crate::overflow::RunDispatchState {
    let mut state = crate::overflow::RunDispatchState::default();
    state
        .tool_result_overlay
        .insert("call-0".into(), "complete turn-scoped result".into());
    state
}

#[tokio::test]
async fn automatic_local_compaction_summarizes_turn_scoped_full_tool_results() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        session_with_preview_tool_result().await,
        options(),
    );
    let state = tool_result_overlay();

    agent
        .compact_locked(
            crate::compaction::Trigger::Proactive(
                crate::CompactionReason::Threshold,
                &state,
                &agent.build_normal_provider_request(&state, "").request,
            ),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .expect("automatic compaction");

    let input = agent.provider().summary_requests()[0].messages[0].text();
    assert!(input.contains("complete turn-scoped result"), "{input}");
    assert!(!input.contains("stored preview"), "{input}");
}

#[tokio::test]
async fn automatic_remote_compaction_sends_turn_scoped_full_tool_results() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::remote_compaction("compact-1", "opaque")])
            .with_remote_compaction(),
        EchoExecutor::default(),
        session_with_preview_tool_result().await,
        options(),
    );
    let state = tool_result_overlay();

    agent
        .compact_locked(
            crate::compaction::Trigger::Proactive(
                crate::CompactionReason::Threshold,
                &state,
                &agent.build_normal_provider_request(&state, "").request,
            ),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .expect("automatic compaction");

    let request = &agent.provider().requests()[0];
    assert!(request.request_remote_compaction);
    let input = request
        .messages
        .iter()
        .flat_map(|message| message.blocks.iter())
        .map(|block| block.text.as_str())
        .collect::<String>();
    assert!(input.contains("complete turn-scoped result"), "{input}");
    assert!(!input.contains("stored preview"), "{input}");
}

#[tokio::test]
async fn cancellation_before_the_append_commits_nothing() {
    let provider = FakeProvider::new(vec![Turn::summary(&structured_summary())]);
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = agent
        .compact("", &mut |_| {}, &cancel)
        .await
        .expect_err("cancellation stops the compaction");
    assert!(error.is_cancelled(), "unexpected error: {error}");
    assert!(agent.session().latest_compaction().is_none());
    assert!(agent.provider().requests().is_empty());
}

#[tokio::test]
async fn a_compaction_with_no_request_sizer_is_rejected() {
    let provider = FakeProvider::new(Vec::new());
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session().await,
        Options {
            request_sizer: None,
            ..options()
        },
    );
    let error = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("sizing is required");
    assert_eq!(
        error.to_string(),
        "invalid compaction summary: invalid compaction summary request: request sizing is unavailable"
    );
    assert!(agent.provider().requests().is_empty());
}

#[tokio::test]
async fn fixed_request_overhead_that_leaves_no_retained_budget_stops_before_summarizing() {
    // The system prompt alone is over the hard trigger, and compaction never
    // touches it, so no summary request can make the ordinary request fit.
    let provider = FakeProvider::new(vec![Turn::summary(&structured_summary())]);
    let agent = Agent::new(
        provider,
        EchoExecutor::default(),
        seeded_session().await,
        Options {
            system_prompt: "p".repeat(90_000),
            compaction: CompactionSettings {
                auto: true,
                hard_input_window: 20_000,
                working_window: 150,
                reserve_tokens: 0,
                keep_recent_tokens: 0,
            },
            ..options()
        },
    );
    let error = agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("the dispatch stops");
    assert_eq!(
        error.to_string(),
        crate::overflow::AUTOMATIC_COMPACTION_HARD_FAILURE_MESSAGE,
        "{error:?}"
    );
    assert!(agent.provider().summary_requests().is_empty());
    assert!(agent.provider().normal_requests().is_empty());
}

#[tokio::test]
async fn a_later_dispatch_over_the_hard_trigger_reports_the_used_attempt() {
    // The first dispatch spends the one proactive attempt. A very large tool
    // result then pushes the second dispatch past the hard trigger.
    let provider = FakeProvider::new(vec![
        Turn::summary(&structured_summary()),
        Turn::tool_call("c1", r#"{"value":1}"#),
    ]);
    let agent = Agent::new(
        provider,
        EchoExecutor {
            content: Some("z".repeat(60_000)),
            persisted: None,
        },
        seeded_session().await,
        Options {
            compaction: tight_compaction(),
            ..options()
        },
    );
    let error = agent
        .run("hello", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("the second dispatch stops");
    assert_eq!(
        error.to_string(),
        crate::overflow::AUTOMATIC_COMPACTION_ATTEMPT_USED_MESSAGE
    );
    assert_eq!(agent.provider().summary_requests().len(), 1);
    assert_eq!(agent.provider().normal_requests().len(), 1);
}
