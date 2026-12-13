//! Run-loop tests: the Claude cache breakpoints of consecutive turns mark an identical prefix even
//! though each turn adds a request-local memory message and a live tool-result overlay.

use super::*;
use otto_provider::codec::claude::protocol::build_request;
use serde_json::Value;

/// Serialized Claude body of every ordinary provider request, in call order.
fn claude_bodies<T: ToolExecutor>(agent: &Agent<FakeProvider, T, MemorySession>) -> Vec<Value> {
    agent
        .provider()
        .normal_requests()
        .iter()
        .map(|request| serde_json::to_value(build_request(request).expect("encodes")).unwrap())
        .collect()
}

/// Wire positions (message index, block index) carrying `cache_control`, in order.
fn breakpoint_positions(body: &Value) -> Vec<(usize, usize)> {
    let mut positions = Vec::new();
    for (message_index, message) in body["messages"].as_array().unwrap().iter().enumerate() {
        for (block_index, block) in message["content"].as_array().unwrap().iter().enumerate() {
            if block.get("cache_control").is_some() {
                positions.push((message_index, block_index));
            }
        }
    }
    positions
}

/// The serialized system plus every message block up to and including the block at `position`.
fn prefix_through(body: &Value, position: (usize, usize)) -> Value {
    let messages = body["messages"].as_array().unwrap();
    let mut prefix: Vec<Value> = messages[..position.0].to_vec();
    let mut last = messages[position.0].clone();
    last["content"]
        .as_array_mut()
        .unwrap()
        .truncate(position.1 + 1);
    prefix.push(last);
    // Cache markers are not part of the cached content.
    for message in &mut prefix {
        for block in message["content"].as_array_mut().unwrap() {
            block.as_object_mut().unwrap().remove("cache_control");
        }
    }
    serde_json::json!({"system": body["system"], "messages": prefix})
}

async fn run_three_turns<T: ToolExecutor>(
    executor: T,
    session: MemorySession,
    turns: Vec<Turn>,
) -> Agent<FakeProvider, T, MemorySession> {
    let agent = Agent::new(
        FakeProvider::new(turns),
        executor,
        session,
        Options {
            memory: Some(Arc::new(FakeMemory::with_records(one_record()))),
            ..options()
        },
    );
    let cancel = CancellationToken::new();
    for input in ["first", "second", "third"] {
        agent.run(input, &mut |_| {}, &cancel).await.expect("run");
    }
    agent
}

/// Asserts that the first request of the third turn finds, at its earliest message breakpoint,
/// the prefix that the first request of the second turn wrote at its own earliest breakpoint.
fn assert_turn_three_reuses_turn_two_prefix(
    bodies: &[Value],
    turn_two_first: usize,
    turn_three_first: usize,
) {
    let written = &bodies[turn_two_first];
    let read = &bodies[turn_three_first];
    assert!(
        written["messages"].to_string().contains("prefers vim"),
        "the second turn carries the request-local memory message"
    );
    assert!(read["messages"].to_string().contains("prefers vim"));
    let written_positions = breakpoint_positions(written);
    let read_positions = breakpoint_positions(read);
    assert_eq!(written_positions.len(), 2, "boundary and last block");
    assert_eq!(read_positions.len(), 3, "two boundaries and last block");
    let written_prefix = prefix_through(written, written_positions[0]);
    let read_prefix = prefix_through(read, read_positions[0]);
    assert_eq!(written_prefix, read_prefix);
    assert!(!written_prefix.to_string().contains("prefers vim"));
    assert!(written_prefix.to_string().contains("first reply"));
    // The later boundary of the third turn precedes its memory message and "third".
    let later = prefix_through(read, read_positions[1]);
    assert!(later.to_string().contains("second reply"));
}

#[tokio::test]
async fn third_turn_reuses_second_turn_cache_prefix_with_memory_message() {
    let agent = run_three_turns(
        EchoExecutor::default(),
        MemorySession::new(),
        vec![
            Turn::text("first reply"),
            Turn::text("second reply"),
            Turn::text("third reply"),
        ],
    )
    .await;
    assert_turn_three_reuses_turn_two_prefix(&claude_bodies(&agent), 1, 2);
}

/// Enables the goal context by advertising `manage_goal` alongside `echo`.
#[derive(Default)]
struct GoalEchoExecutor(EchoExecutor);

#[async_trait::async_trait]
impl ToolExecutor for GoalEchoExecutor {
    fn definitions(&self) -> Vec<ToolDefinition> {
        let mut definitions = self.0.definitions();
        definitions.push(ToolDefinition {
            name: "manage_goal".into(),
            description: "records goal state".into(),
            parameters: Some(raw(r#"{"type":"object"}"#)),
        });
        definitions
    }

    async fn execute(
        &self,
        call: otto_core::tool::ToolCall<'_>,
        control: &dyn OperationControl,
    ) -> otto_core::tool::ToolExecution {
        self.0.execute(call, control).await
    }
}

/// A session whose goal adds the request-local snapshot. A draft goal needs
/// no disposition, so ordinary text turns still finish successfully.
async fn session_with_goal(active: bool) -> MemorySession {
    let session = MemorySession::new();
    let mut goal =
        otto_core::goal::Goal::new_draft(1, "Ship it".into(), vec!["Tests pass".into()], 2)
            .unwrap();
    if active {
        goal = goal.activate(None).unwrap();
    }
    assert!(session.compare_and_set_goal(None, &goal).await.unwrap());
    session
}

/// Turn-boundary reuse is unchanged by the request-local goal snapshot.
#[tokio::test]
async fn third_turn_reuses_second_turn_cache_prefix_with_goal_snapshot() {
    let agent = run_three_turns(
        GoalEchoExecutor::default(),
        session_with_goal(false).await,
        vec![
            Turn::text("first reply"),
            Turn::text("second reply"),
            Turn::text("third reply"),
        ],
    )
    .await;
    let bodies = claude_bodies(&agent);
    assert!(
        bodies[1]["messages"]
            .to_string()
            .contains("Runtime goal snapshot")
    );
    assert_turn_three_reuses_turn_two_prefix(&bodies, 1, 2);
}

/// Within one tool loop, each request must find the prefix the previous
/// request wrote at its last breakpoint. A trailing request-local message
/// that moves every request must not carry that breakpoint.
#[tokio::test]
async fn tool_loop_request_reuses_previous_request_last_breakpoint_with_open_goal() {
    let session = session_with_goal(true).await;
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::tool_call("c1", r#"{"value":1}"#),
            Turn::tool_call("c2", r#"{"value":2}"#),
            Turn::text("done"),
        ]),
        GoalEchoExecutor::default(),
        session,
        options(),
    );
    let _ = agent
        .run("first", &mut |_| {}, &CancellationToken::new())
        .await;
    let bodies = claude_bodies(&agent);
    assert!(bodies.len() >= 2, "a tool loop sends several requests");
    assert!(
        bodies[0]["messages"]
            .to_string()
            .contains("Runtime goal snapshot")
    );
    for pair in bodies.windows(2) {
        let written_positions = breakpoint_positions(&pair[0]);
        let written_last = *written_positions.last().expect("last breakpoint");
        // Context coalesces into the preceding user message; check the
        // trailing snapshot block itself, which carries no breakpoint.
        let tail = pair[0]["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .to_string();
        assert!(tail.contains("Runtime goal snapshot"));
        assert!(!tail.contains("cache_control"), "{tail}");
        assert!(
            reads_prefix_within_lookback(&pair[1], &prefix_through(&pair[0], written_last)),
            "the next request does not read the previous last cached prefix:\nwritten tail = {tail}\nread messages = {}",
            pair[1]["messages"]
        );
    }
}

/// Anthropic looks back at most 20 blocks from a breakpoint for an entry an
/// earlier request wrote at a block boundary.
const LOOKBACK_BLOCKS: usize = 20;

/// Whether `body` contains `prefix` ending at a block that is a breakpoint or
/// at most `LOOKBACK_BLOCKS` blocks before one.
fn reads_prefix_within_lookback(body: &Value, prefix: &Value) -> bool {
    let mut linear = 0;
    let mut matched = None;
    let mut breakpoints = Vec::new();
    for (message_index, message) in body["messages"].as_array().unwrap().iter().enumerate() {
        for (block_index, block) in message["content"].as_array().unwrap().iter().enumerate() {
            if matched.is_none() && prefix_through(body, (message_index, block_index)) == *prefix {
                matched = Some(linear);
            }
            if block.get("cache_control").is_some() {
                breakpoints.push(linear);
            }
            linear += 1;
        }
    }
    matched.is_some_and(|at| {
        breakpoints
            .iter()
            .any(|breakpoint| (at..=at + LOOKBACK_BLOCKS).contains(breakpoint))
    })
}

#[tokio::test]
async fn later_turn_reuses_cache_prefix_after_a_tool_result_overlay() {
    let agent = run_three_turns(
        EchoExecutor {
            persisted: Some("[stored placeholder]".into()),
            content: Some("live tool text".into()),
        },
        MemorySession::new(),
        vec![
            Turn::text("first reply"),
            Turn::tool_call("c1", r#"{"value":1}"#),
            Turn::text("second reply"),
            Turn::text("third reply"),
        ],
    )
    .await;
    let bodies = claude_bodies(&agent);
    // Requests: 0 = turn one; 1, 2 = turn two (2 carries the live tool text);
    // 3 = turn three, which sends the stored placeholder instead.
    assert!(bodies[2]["messages"].to_string().contains("live tool text"));
    assert!(!bodies[3]["messages"].to_string().contains("live tool text"));
    assert!(
        bodies[3]["messages"]
            .to_string()
            .contains("stored placeholder")
    );
    // The turn-two request that carried the live text wrote the prefix that
    // ends before "second"; turn three reads exactly that prefix.
    assert_turn_three_reuses_turn_two_prefix(&bodies, 2, 3);
}
