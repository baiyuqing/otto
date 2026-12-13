//! The `Session` trait implementation for [`Store`].

use super::*;

#[async_trait::async_trait]
impl Session for Store {
    fn session_id(&self) -> Option<String> {
        Some(self.header().id)
    }

    fn memory_references(&self) -> Vec<otto_core::session::TurnMemoryReferences> {
        let state = self.lock().expect("session mutex");
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        build_context(&state.entries, leaf)
            .expect("stored session remains a valid context")
            .0
            .memory_references
    }

    fn messages(&self) -> Vec<Message> {
        Store::messages(self)
    }

    fn model_messages(&self) -> Vec<Message> {
        let state = self.lock().expect("session mutex");
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        build_context(&state.entries, leaf)
            .expect("stored session remains a valid context")
            .0
            .model_messages
    }

    async fn append(&self, message: Message) -> Result<(), SessionError> {
        self.append_message(&message)
            .map_err(|error| SessionError::Persist(error.to_string()))
    }

    async fn append_input_if_absent(
        &self,
        input_id: &str,
        message: Message,
    ) -> Result<otto_core::session::AppendOutcome, SessionError> {
        match Store::append_input_if_absent(self, input_id, &message) {
            Ok(true) => Ok(otto_core::session::AppendOutcome::Appended),
            Ok(false) => Ok(otto_core::session::AppendOutcome::AlreadyPresent),
            Err(error) => Err(SessionError::Persist(error.to_string())),
        }
    }

    fn has_input(&self, input_id: &str) -> bool {
        Store::has_input(self, input_id)
    }

    fn latest_compaction(&self) -> Option<CompactionMetadata> {
        Store::latest_compaction(self)
    }

    fn remote_compaction(&self) -> Option<otto_core::session::RemoteCompaction> {
        let state = self.lock().expect("session mutex");
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        build_context(&state.entries, leaf)
            .expect("stored session remains a valid context")
            .0
            .remote_compaction
    }

    fn post_remote_compaction_messages(&self) -> Vec<Message> {
        let state = self.lock().expect("session mutex");
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        build_context(&state.entries, leaf)
            .expect("stored session remains a valid context")
            .0
            .post_remote_compaction_messages
    }

    async fn append_remote_compaction(
        &self,
        checkpoint: otto_core::session::RemoteCompaction,
    ) -> Result<(), SessionError> {
        let encoded = otto_core::session::encode_remote_compaction(&checkpoint)
            .map_err(|error| SessionError::Persist(error.to_string()))?;
        Store::append_custom_entry(
            self,
            otto_core::session::REMOTE_COMPACTION_CUSTOM_TYPE,
            &encoded,
        )
        .map_err(|error| SessionError::Persist(error.to_string()))
    }

    async fn append_compaction(
        &self,
        checkpoint: CompactionCheckpoint,
    ) -> Result<CompactionMetadata, SessionError> {
        Store::append_compaction(self, &checkpoint)
            .map_err(|error| SessionError::Persist(error.to_string()))
    }

    fn local_compaction_revision(&self) -> Option<String> {
        let state = self.lock().ok()?;
        crate::recall::revision(&state).map(str::to_owned)
    }

    fn citation_sources(
        &self,
        ids: &[String],
        inherited: &[otto_core::session::recall::SourceRef],
        redactor: &dyn otto_core::session::recall::RecallRedaction,
    ) -> Option<otto_core::session::recall::CitationSources> {
        self.recall_citation_sources(ids, inherited, redactor)
    }

    async fn append_local_compaction(
        &self,
        checkpoint: CompactionCheckpoint,
        revision: Option<&str>,
    ) -> Result<CompactionMetadata, SessionError> {
        self.append_compaction_at(&checkpoint, revision)
            .map_err(|error| SessionError::Persist(error.to_string()))
    }

    async fn append_operation_fact(&self, fact: OperationFact) -> Result<(), SessionError> {
        Store::append_operation_fact(self, fact)
            .map_err(|error| SessionError::Persist(error.to_string()))
    }

    fn operation_ledger(&self) -> OperationLedger {
        Store::operation_ledger(self)
    }

    fn observed_capabilities(&self) -> Option<otto_core::session::Capabilities> {
        let state = self.lock().expect("session mutex");
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        build_context(&state.entries, leaf)
            .expect("stored session remains a valid context")
            .0
            .observed_capabilities
    }

    fn interrupted_turn(&self) -> Option<otto_core::session::InterruptedTurn> {
        let state = self.lock().expect("session mutex");
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        build_context(&state.entries, leaf)
            .expect("stored session remains a valid context")
            .0
            .interrupted_turn
    }

    fn goal(&self) -> Option<otto_core::goal::Goal> {
        let state = self.lock().expect("session mutex");
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        build_context(&state.entries, leaf)
            .expect("stored session remains a valid context")
            .0
            .goal
    }

    async fn compare_and_set_goal(
        &self,
        expected: Option<&otto_core::goal::Goal>,
        goal: &otto_core::goal::Goal,
    ) -> Result<bool, SessionError> {
        if !goal.is_valid() {
            return Err(SessionError::Persist("malformed otto.goal data".into()));
        }
        let encoded = serde_json::to_string(goal)
            .map_err(|error| SessionError::Persist(error.to_string()))?;
        let recorded = recording::custom_data(otto_core::goal::GOAL_CUSTOM_TYPE, &encoded);
        let recorded_goal: otto_core::goal::Goal = serde_json::from_str(&recorded)
            .map_err(|_| SessionError::Persist("malformed otto.goal data".into()))?;
        if !recorded_goal.is_valid() {
            return Err(SessionError::Persist("malformed otto.goal data".into()));
        }
        let mut state = self
            .lock()
            .map_err(|error| SessionError::Persist(error.to_string()))?;
        state
            .writable()
            .map_err(|error| SessionError::Persist(error.to_string()))?;
        let leaf = state.leaf_id.as_deref().unwrap_or_default();
        let current = build_context(&state.entries, leaf)
            .map_err(|error| SessionError::Persist(error.to_string()))?
            .0
            .goal;
        if current.as_ref() != expected {
            return Ok(false);
        }
        state
            .append_custom_entry_unchecked(otto_core::goal::GOAL_CUSTOM_TYPE, &recorded)
            .map_err(|error| SessionError::Persist(error.to_string()))?;
        Ok(true)
    }

    fn plan(&self) -> Vec<otto_core::session::PlanStep> {
        self.lock()
            .map(|state| state.plan.clone())
            .unwrap_or_default()
    }

    async fn append_custom(&self, custom_type: &str, data: &str) -> Result<(), SessionError> {
        Store::append_custom_entry(self, custom_type, data)
            .map_err(|error| SessionError::Persist(error.to_string()))
    }
}
