//! The tools built with a session handle, the authorization evidence a
//! `prompt` item writes to that session, and the argument limits.

use std::sync::Mutex;

use otto_core::session_error::SessionError;
use otto_transcript::operation::OperationFact;
use otto_transcript::{
    AppendOutcome, Capabilities, CompactionCheckpoint, CompactionMetadata, Header, InterruptedTurn,
    MemorySession, PlanStep, RuntimeMetadata, Session, TurnMemoryReferences,
};

use super::*;
use crate::Store;
use otto_tool::testutil::run;

/// The review context the session returns for `otto.authorization`.
const REVIEW_CONTEXT: &str = r#"{"trusted_user_messages":["check the build every day"],"instructions":["be brief"],"evidence_digest":"e1","policy_digest":"p1"}"#;

/// A session that records `append_custom` calls and returns
/// [`REVIEW_CONTEXT`] as its authorization record. Message operations go to
/// an in-memory session.
#[derive(Default)]
struct RecordingSession {
    messages: MemorySession,
    customs: Mutex<Vec<(String, String)>>,
}

impl RecordingSession {
    fn customs(&self) -> Vec<(String, String)> {
        self.customs.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Session for RecordingSession {
    fn messages(&self) -> Vec<otto_core::model::Message> {
        self.messages.messages()
    }
    async fn append(&self, message: otto_core::model::Message) -> Result<(), SessionError> {
        self.messages.append(message).await
    }
    fn latest_compaction(&self) -> Option<CompactionMetadata> {
        None
    }
    async fn append_compaction(
        &self,
        checkpoint: CompactionCheckpoint,
    ) -> Result<CompactionMetadata, SessionError> {
        self.messages.append_compaction(checkpoint).await
    }
    async fn append_operation_fact(&self, fact: OperationFact) -> Result<(), SessionError> {
        self.messages.append_operation_fact(fact).await
    }
    async fn append_custom(&self, custom_type: &str, data: &str) -> Result<(), SessionError> {
        self.customs
            .lock()
            .unwrap()
            .push((custom_type.into(), data.into()));
        Ok(())
    }
    fn observed_capabilities(&self) -> Option<Capabilities> {
        None
    }
    fn interrupted_turn(&self) -> Option<InterruptedTurn> {
        None
    }
    fn plan(&self) -> Vec<PlanStep> {
        Vec::new()
    }
    fn memory_references(&self) -> Vec<TurnMemoryReferences> {
        Vec::new()
    }
    async fn append_input_if_absent(
        &self,
        input_id: &str,
        message: otto_core::model::Message,
    ) -> Result<AppendOutcome, SessionError> {
        self.messages
            .append_input_if_absent(input_id, message)
            .await
    }
    fn has_input(&self, input_id: &str) -> bool {
        self.messages.has_input(input_id)
    }
}

impl otto_session::SessionHandle for RecordingSession {
    fn header(&self) -> Header {
        Header::default()
    }
    fn name(&self) -> String {
        String::new()
    }
    fn path(&self) -> String {
        String::new()
    }
    fn rename(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
    fn update_thinking_level(&self, _thinking: &str) -> Result<(), String> {
        Ok(())
    }
    fn update_runtime(&self, _runtime: &RuntimeMetadata) -> Result<(), String> {
        Ok(())
    }
    fn close(&self) -> Result<(), String> {
        Ok(())
    }
    fn custom_data(&self, custom_type: &str) -> Option<String> {
        (custom_type == otto_approval::reviewer::CONTEXT_CUSTOM_TYPE)
            .then(|| REVIEW_CONTEXT.to_string())
    }
}

fn context() -> Context {
    let turn = TurnOrigin::default();
    turn.set(Some(Origin::chat("telegram", "42").unwrap()));
    Context {
        store: Some(Arc::new(Store::open_in_memory().unwrap())),
        origin: Arc::new(turn),
        session_id: "sess".into(),
        workspace: "/work".into(),
    }
}

fn tool<'a>(tools: &'a [Box<dyn Tool + Send + Sync>], name: &str) -> &'a (dyn Tool + Send + Sync) {
    tools
        .iter()
        .find(|tool| tool.definition().name == name)
        .unwrap()
        .as_ref()
}

#[tokio::test]
async fn tools_with_session_builds_the_three_tools_and_records_prompt_authority() {
    let context = context();
    let session = Arc::new(RecordingSession::default());
    let tools = tools_with_session(&context, session.clone());
    let names: Vec<_> = tools.iter().map(|tool| tool.definition().name).collect();
    assert_eq!(names, ["schedule", "schedule_list", "schedule_cancel"]);

    let created = run(
        tool(&tools, "schedule"),
        r#"{"prompt":"check the build","seconds":60}"#,
    )
    .await;
    assert!(!created.is_error, "{created:?}");
    let customs = session.customs();
    assert_eq!(customs.len(), 1, "{customs:?}");
    assert_eq!(customs[0].0, "otto.schedule.s1");
    let authority: serde_json::Value = serde_json::from_str(&customs[0].1).unwrap();
    assert_eq!(
        authority,
        json!({
            "body_digest": otto_approval::digest("check the build"),
            "source_session": "sess",
            "context": serde_json::from_str::<serde_json::Value>(REVIEW_CONTEXT).unwrap(),
        })
    );

    // A text item runs nothing, so it records no authority.
    let text = run(
        tool(&tools, "schedule"),
        r#"{"text":"stand up","seconds":60}"#,
    )
    .await;
    assert!(!text.is_error, "{text:?}");
    assert_eq!(session.customs().len(), 1);

    let listing = run(tool(&tools, "schedule_list"), "{}").await;
    assert_eq!(listing.content.lines().count(), 3, "{}", listing.content);
    let cancelled = run(tool(&tools, "schedule_cancel"), r#"{"id":"s2"}"#).await;
    assert_eq!(cancelled.content, "cancelled s2: stand up");
}

async fn schedule(context: &Context, arguments: &str) -> ToolResult {
    run(&ScheduleTool(context.clone(), None), arguments).await
}

#[tokio::test]
async fn seconds_accepts_up_to_30_days() {
    let context = context();
    let result = schedule(&context, r#"{"text":"a","seconds":2592000}"#).await;
    assert!(!result.is_error, "{result:?}");
    let first = result.content.lines().next().unwrap();
    assert!(first.contains("(in 720h0m)"), "{first}");
    for seconds in [0, 2592001] {
        let arguments = format!(r#"{{"text":"a","seconds":{seconds}}}"#);
        let rejected = schedule(&context, &arguments).await;
        assert!(rejected.is_error, "{arguments}");
        assert_eq!(rejected.content, "seconds must be between 1 and 2592000");
    }
}

#[tokio::test]
async fn text_and_prompt_accept_exactly_their_maximum_length() {
    let context = context();
    let text = format!(r#"{{"text":"{}","seconds":5}}"#, "t".repeat(500));
    let result = schedule(&context, &text).await;
    assert!(!result.is_error, "{result:?}");
    let prompt = format!(r#"{{"prompt":"{}","seconds":5}}"#, "p".repeat(2000));
    let result = schedule(&context, &prompt).await;
    assert!(!result.is_error, "{result:?}");
    let items = context
        .store
        .as_ref()
        .unwrap()
        .list(&context.origin.get().unwrap(), Utc::now())
        .unwrap();
    let lengths: Vec<_> = items.iter().map(|item| item.body.chars().count()).collect();
    assert_eq!(lengths, [500, 2000]);

    let too_long = format!(r#"{{"text":"{}","seconds":5}}"#, "t".repeat(501));
    assert_eq!(
        schedule(&context, &too_long).await.content,
        "text must be 1 to 500 characters after trimming, got 501"
    );
}

#[tokio::test]
async fn a_recurring_item_is_listed_with_its_rule_and_time() {
    let context = context();
    let result = schedule(
        &context,
        r#"{"text":"stand up","at":"08:00","repeat":"daily"}"#,
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    let item = context
        .store
        .as_ref()
        .unwrap()
        .list(&context.origin.get().unwrap(), Utc::now())
        .unwrap()
        .remove(0);
    let listing = run(&ListTool(context.clone()), "{}").await.content;
    let line = listing.lines().nth(1).unwrap();
    assert_eq!(
        line,
        format!(
            "s1 text daily 08:00 next {}: stand up",
            format_local(item.due_at)
        )
    );
}
