use super::*;
use crate::MemorySession;

#[tokio::test]
async fn memory_session_keeps_the_session_contract() {
    session(&MemorySession::new, None).await.unwrap();
}

/// A wrapper that forgets one forward: the check that guards it must
/// name the broken guarantee.
struct Forgets(MemorySession, Forgotten);

#[derive(Clone, Copy, PartialEq)]
enum Forgotten {
    Inputs,
    Plan,
    MemoryReferences,
}

#[async_trait::async_trait]
impl Session for Forgets {
    fn memory_references(&self) -> Vec<crate::TurnMemoryReferences> {
        if self.1 == Forgotten::MemoryReferences {
            return Vec::new();
        }
        self.0.memory_references()
    }

    fn messages(&self) -> Vec<Message> {
        self.0.messages()
    }
    async fn append(&self, message: Message) -> Result<(), crate::SessionError> {
        self.0.append(message).await
    }
    fn latest_compaction(&self) -> Option<crate::CompactionMetadata> {
        self.0.latest_compaction()
    }
    async fn append_compaction(
        &self,
        checkpoint: CompactionCheckpoint,
    ) -> Result<crate::CompactionMetadata, crate::SessionError> {
        self.0.append_compaction(checkpoint).await
    }
    async fn append_operation_fact(&self, fact: OperationFact) -> Result<(), crate::SessionError> {
        self.0.append_operation_fact(fact).await
    }
    fn operation_ledger(&self) -> crate::OperationLedger {
        self.0.operation_ledger()
    }
    async fn append_custom(
        &self,
        custom_type: &str,
        data: &str,
    ) -> Result<(), crate::SessionError> {
        self.0.append_custom(custom_type, data).await
    }
    fn observed_capabilities(&self) -> Option<Capabilities> {
        self.0.observed_capabilities()
    }
    fn interrupted_turn(&self) -> Option<InterruptedTurn> {
        self.0.interrupted_turn()
    }

    fn plan(&self) -> Vec<crate::PlanStep> {
        if self.1 == Forgotten::Plan {
            return Vec::new();
        }
        self.0.plan()
    }
    async fn append_input_if_absent(
        &self,
        input_id: &str,
        message: Message,
    ) -> Result<AppendOutcome, crate::SessionError> {
        if self.1 != Forgotten::Inputs {
            return self.0.append_input_if_absent(input_id, message).await;
        }
        self.0
            .append(message)
            .await
            .map(|()| AppendOutcome::Appended)
    }
    fn has_input(&self, input_id: &str) -> bool {
        self.0.has_input(input_id)
    }
}

#[tokio::test]
async fn a_wrapper_that_drops_a_guarantee_fails_the_named_check() {
    for (forgotten, check) in [
        (Forgotten::Inputs, "session.input_id"),
        (Forgotten::Plan, "session.plan"),
        (Forgotten::MemoryReferences, "session.memory_references"),
    ] {
        let failure = session(&|| Forgets(MemorySession::new(), forgotten), None)
            .await
            .expect_err("the broken wrapper must fail");
        assert_eq!(failure.check, check, "{failure}");
    }
}

/// One broken property of [`Faulty`]. Each variant changes exactly one
/// observable result of the wrapped [`MemorySession`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// `messages` returns the transcript newest first.
    ReversedMessages,
    /// `messages` returns every message with an empty id.
    MissingIds,
    /// `messages` returns every message with the same id.
    RepeatedIds,
    /// `append` and `append_operation_fact` report success for an append the
    /// inner session rejected.
    AcceptsRejected,
    /// `has_input` returns `true` for every input id.
    HasEveryInput,
    /// `has_input` returns `false` for every input id.
    HasNoInput,
    /// `append_input_if_absent` appends a repeated input id again.
    RepeatsInput,
    /// `interrupted_turn` returns `None`.
    NoInterruptedTurn,
    /// An `otto.capabilities` record is dropped once a record exists, so the
    /// first record stays in force.
    FirstCapabilitiesWin,
    /// `observed_capabilities` returns `None`.
    NoCapabilities,
    /// Attempt facts are stored without their retry safety.
    DropsRetrySafety,
    /// `model_messages` returns every message with an empty context type, so
    /// the compaction summary is no longer marked.
    UnmarkedSummary,
    /// `plan` returns no steps.
    NoPlan,
    /// `memory_references` returns each turn with no records.
    EmptyRecall,
    /// `memory_references` returns each turn with an empty user message id.
    LostAnchor,
    /// `memory_references` returns no turns.
    NoMemoryReferences,
    /// `latest_compaction` returns the checkpoint without its memory records.
    DropsCheckpointMemory,
}

struct Faulty(MemorySession, Fault);

impl Faulty {
    fn fresh(fault: Fault) -> Self {
        Self(MemorySession::new(), fault)
    }

    fn swallow<T: Default>(
        &self,
        result: Result<T, crate::SessionError>,
    ) -> Result<T, crate::SessionError> {
        match result {
            Err(_) if self.1 == Fault::AcceptsRejected => Ok(T::default()),
            other => other,
        }
    }
}

#[async_trait::async_trait]
impl Session for Faulty {
    fn messages(&self) -> Vec<Message> {
        let mut messages = self.0.messages();
        match self.1 {
            Fault::ReversedMessages => messages.reverse(),
            Fault::MissingIds => messages.iter_mut().for_each(|message| message.id.clear()),
            Fault::RepeatedIds => messages
                .iter_mut()
                .for_each(|message| message.id = "m".into()),
            _ => {}
        }
        messages
    }
    fn model_messages(&self) -> Vec<Message> {
        let mut messages = self.0.model_messages();
        if self.1 == Fault::UnmarkedSummary {
            messages
                .iter_mut()
                .for_each(|message| message.context_type.clear());
        }
        messages
    }
    async fn append(&self, message: Message) -> Result<(), crate::SessionError> {
        let result = self.0.append(message).await;
        self.swallow(result)
    }
    fn latest_compaction(&self) -> Option<crate::CompactionMetadata> {
        let mut latest = self.0.latest_compaction();
        if let (Fault::DropsCheckpointMemory, Some(latest)) = (self.1, latest.as_mut()) {
            latest.details.memory_records.clear();
        }
        latest
    }
    async fn append_compaction(
        &self,
        checkpoint: CompactionCheckpoint,
    ) -> Result<crate::CompactionMetadata, crate::SessionError> {
        self.0.append_compaction(checkpoint).await
    }
    async fn append_operation_fact(
        &self,
        mut fact: OperationFact,
    ) -> Result<(), crate::SessionError> {
        if let (Fault::DropsRetrySafety, OperationFact::Attempt { retry_safety, .. }) =
            (self.1, &mut fact)
        {
            *retry_safety = None;
        }
        let result = self.0.append_operation_fact(fact).await;
        self.swallow(result)
    }
    fn operation_ledger(&self) -> crate::OperationLedger {
        self.0.operation_ledger()
    }
    async fn append_custom(
        &self,
        custom_type: &str,
        data: &str,
    ) -> Result<(), crate::SessionError> {
        if self.1 == Fault::FirstCapabilitiesWin
            && custom_type == CAPABILITIES_CUSTOM_TYPE
            && self.0.observed_capabilities().is_some()
        {
            return Ok(());
        }
        self.0.append_custom(custom_type, data).await
    }
    fn observed_capabilities(&self) -> Option<Capabilities> {
        if self.1 == Fault::NoCapabilities {
            return None;
        }
        self.0.observed_capabilities()
    }
    fn interrupted_turn(&self) -> Option<InterruptedTurn> {
        if self.1 == Fault::NoInterruptedTurn {
            return None;
        }
        self.0.interrupted_turn()
    }
    fn plan(&self) -> Vec<PlanStep> {
        if self.1 == Fault::NoPlan {
            return Vec::new();
        }
        self.0.plan()
    }
    fn memory_references(&self) -> Vec<crate::TurnMemoryReferences> {
        let mut turns = self.0.memory_references();
        match self.1 {
            Fault::EmptyRecall => turns.iter_mut().for_each(|turn| turn.records.clear()),
            Fault::LostAnchor => turns
                .iter_mut()
                .for_each(|turn| turn.user_message_id.clear()),
            Fault::NoMemoryReferences => turns.clear(),
            _ => {}
        }
        turns
    }
    async fn append_input_if_absent(
        &self,
        input_id: &str,
        message: Message,
    ) -> Result<AppendOutcome, crate::SessionError> {
        if self.1 == Fault::RepeatsInput {
            return self
                .0
                .append(message)
                .await
                .map(|()| AppendOutcome::Appended);
        }
        self.0.append_input_if_absent(input_id, message).await
    }
    fn has_input(&self, input_id: &str) -> bool {
        match self.1 {
            Fault::HasEveryInput => true,
            Fault::HasNoInput => false,
            _ => self.0.has_input(input_id),
        }
    }
}

/// Asserts that `outcome` is a failure of `check` whose detail contains
/// `detail`.
fn assert_failure(outcome: Result<(), Failure>, check: &str, detail: &str, fault: Fault) {
    let failure = outcome.expect_err(&format!("{fault:?} must fail {check}"));
    assert_eq!(failure.check, check, "{fault:?}: {failure}");
    assert!(failure.detail.contains(detail), "{fault:?}: {failure}");
}

#[tokio::test]
async fn the_unfaulted_wrapper_passes_every_check_and_reopen() {
    let reopen = |session: Faulty| session;
    session(&|| Faulty::fresh(Fault::None), Some(&reopen))
        .await
        .unwrap();
    session_reopen(MemorySession::new(), &|session| session)
        .await
        .unwrap();
}

#[tokio::test]
async fn session_order_fails_for_reordered_or_unidentified_messages() {
    for (fault, detail) in [
        (
            Fault::ReversedMessages,
            r#"messages out of order: ["three", "two", "one"]"#,
        ),
        (Fault::MissingIds, "a stored message has no id"),
        (Fault::RepeatedIds, "message ids repeat"),
    ] {
        let outcome = session_order(&Faulty::fresh(fault)).await;
        assert_failure(outcome, "session.order", detail, fault);
    }
}

#[tokio::test]
async fn session_tool_sequence_fails_when_a_rejected_append_reports_success() {
    let fault = Fault::AcceptsRejected;
    let outcome = session_tool_sequence(&Faulty::fresh(fault)).await;
    assert_failure(
        outcome,
        "session.tool_sequence",
        "a tool result without a pending call was accepted",
        fault,
    );
}

#[tokio::test]
async fn session_input_id_fails_when_has_input_reports_an_unseen_id() {
    let fault = Fault::HasEveryInput;
    let outcome = session_input_id(&Faulty::fresh(fault)).await;
    assert_failure(
        outcome,
        "session.input_id",
        "has_input disagrees with the transcript",
        fault,
    );
}

#[tokio::test]
async fn session_turns_fails_when_the_open_turn_is_not_reported() {
    let fault = Fault::NoInterruptedTurn;
    let outcome = session_turns(&Faulty::fresh(fault)).await;
    assert_failure(
        outcome,
        "session.turns",
        "an unended turn is not interrupted: None",
        fault,
    );
}

#[tokio::test]
async fn session_capabilities_fails_when_an_older_record_stays_in_force() {
    let fault = Fault::FirstCapabilitiesWin;
    let outcome = session_capabilities(&Faulty::fresh(fault)).await;
    assert_failure(
        outcome,
        "session.capabilities",
        r#"the latest record does not win: Some(["read"])"#,
        fault,
    );
}

#[tokio::test]
async fn session_operations_fails_for_a_wrong_ledger_or_an_accepted_conflict() {
    for (fault, detail) in [
        (
            Fault::DropsRetrySafety,
            "the ledger does not hold the folded operation",
        ),
        (
            Fault::AcceptsRejected,
            "a conflicting terminal fact was accepted",
        ),
    ] {
        let outcome = session_operations(&Faulty::fresh(fault)).await;
        assert_failure(outcome, "session.operations", detail, fault);
    }
}

#[tokio::test]
async fn session_compaction_fails_when_the_summary_is_not_marked() {
    let fault = Fault::UnmarkedSummary;
    let outcome = session_compaction(&Faulty::fresh(fault)).await;
    assert_failure(
        outcome,
        "session.compaction",
        "model context is not summary + retained",
        fault,
    );
}

#[tokio::test]
async fn session_memory_references_fails_for_a_lost_anchor_or_checkpoint_records() {
    for (fault, detail) in [
        (
            Fault::LostAnchor,
            "before compaction: references are not the two anchored turns",
        ),
        (
            Fault::DropsCheckpointMemory,
            "checkpoint memory details changed: [] Complete",
        ),
    ] {
        let outcome = memory_references::session_memory_references(&Faulty::fresh(fault)).await;
        assert_failure(outcome, "session.memory_references", detail, fault);
    }
}

#[tokio::test]
async fn session_reopen_fails_for_a_recall_listed_without_records() {
    let fault = Fault::EmptyRecall;
    let outcome = session_reopen(Faulty::fresh(fault), &|session| session).await;
    assert_failure(
        outcome,
        "session.reopen",
        "the recall record is not listed before reopen",
        fault,
    );
}

#[tokio::test]
async fn session_reopen_fails_for_each_property_lost_on_reopen() {
    for (fault, detail) in [
        (Fault::ReversedMessages, "messages changed"),
        (Fault::HasNoInput, "the input id was lost"),
        (Fault::NoInterruptedTurn, "the interrupted turn was lost"),
        (Fault::NoCapabilities, "the capabilities record was lost"),
        (Fault::NoPlan, "the plan was lost"),
        (Fault::NoMemoryReferences, "memory references changed"),
        (
            Fault::RepeatsInput,
            "a delivered input was appended again after reopen",
        ),
    ] {
        let reopen = move |session: Faulty| Faulty(session.0, fault);
        let outcome = session_reopen(Faulty::fresh(Fault::None), &reopen).await;
        assert_failure(outcome, "session.reopen", detail, fault);
    }
}
