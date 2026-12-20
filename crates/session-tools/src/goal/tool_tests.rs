//! Tests of `manage_goal` through its `Tool` interface: the user reference
//! that authorizes `draft`, `activate`, `pause`, `cancel` and `resume`, the
//! evidence `achieved` cites, the actions that move an open goal without a
//! user reference, and the published definition. The fixture those tests
//! share is here.

use super::*;
use otto_core::goal::OpenExecution;
use otto_core::model::{Block, Message};
use otto_transcript::MemorySession;

mod authorization_tests;
mod definition_tests;
mod evidence_tests;
mod transition_tests;

/// The message id of the user message most tests cite.
const USER_ID: &str = "user-1";
/// The input id of that message.
const USER_INPUT_ID: &str = "input-1";

/// The refusal for a transition the goal's phase, a missing note, the retry
/// cap or a missing user reference does not allow.
const INVALID_TRANSITION: &str = "invalid transition, missing note, retry limit, or missing explicit user reference; goal unchanged";

/// A `ManageGoal` over an in-memory session.
struct Fixture {
    session: Arc<MemorySession>,
    tool: ManageGoal,
}

impl Fixture {
    /// A session without a goal or messages.
    fn new() -> Self {
        let session = Arc::new(MemorySession::new());
        let tool = ManageGoal::new(session.clone(), &[]);
        Self { session, tool }
    }

    /// A session whose current goal is `goal`.
    async fn with_goal(goal: &Goal) -> Self {
        let fixture = Self::new();
        assert!(
            fixture
                .session
                .compare_and_set_goal(None, goal)
                .await
                .unwrap()
        );
        fixture
    }

    /// Appends a message with one text block; `input_id` may be empty.
    async fn message(&self, role: Role, id: &str, input_id: &str, text: &str) {
        let message = Message {
            id: id.into(),
            input_id: input_id.into(),
            role,
            blocks: vec![Block::text(text)],
            ..Default::default()
        };
        self.session.append(message).await.unwrap();
    }

    /// Appends the user message [`USER_ID`] (input [`USER_INPUT_ID`]) with `text`.
    async fn user_says(&self, text: &str) {
        self.message(Role::User, USER_ID, USER_INPUT_ID, text).await;
    }

    async fn call(&self, request: serde_json::Value) -> ToolResult {
        let arguments = RawValue::from_string(request.to_string()).unwrap();
        self.tool
            .execute(&arguments, &CancellationToken::new())
            .await
    }
}

/// A revision-1 draft of "Fix duplicate exports" with `criteria` and `max_retries`.
fn draft(criteria: &[&str], max_retries: u8) -> Goal {
    let criteria = criteria.iter().map(|text| (*text).to_owned()).collect();
    Goal::new_draft(1, "Fix duplicate exports".into(), criteria, max_retries).unwrap()
}

/// [`draft`] activated: open and ready, still revision 1.
fn ready(criteria: &[&str], max_retries: u8) -> Goal {
    draft(criteria, max_retries).activate(None).unwrap()
}

/// Asserts that `result` is a success that reports the goal now stored in
/// `session`, and returns that goal.
fn assert_updated(result: &ToolResult, session: &MemorySession) -> Goal {
    assert!(!result.is_error, "{}", result.content);
    let goal = session.goal().expect("the tool stored a goal");
    let expected = format!("Goal updated: {}", serde_json::to_string(&goal).unwrap());
    assert_eq!(result.content, expected);
    goal
}

/// Asserts that `result` is the refusal `reason` and that the stored goal is
/// still `before`.
fn assert_refused(
    result: &ToolResult,
    reason: &str,
    session: &MemorySession,
    before: Option<&Goal>,
) {
    assert!(result.is_error, "accepted: {}", result.content);
    assert_eq!(result.content, reason);
    assert_eq!(session.goal().as_ref(), before);
}
