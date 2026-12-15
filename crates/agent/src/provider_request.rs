//! Builds the request shared by ordinary provider steps and the context report.

use super::*;

pub(super) struct OrdinaryRequest {
    pub(super) request: Request,
    pub(super) estimate: i64,
    /// The slot assigned at insertion, carried out of band through the hook
    /// and guard. Neither inserts, removes, nor reorders messages.
    pub(super) memory_index: Option<usize>,
    pub(super) memory_report_offered: bool,
}

impl<P: Provider, T: ToolExecutor, S: Session> Agent<P, T, S> {
    /// The messages are clones, so the overlay substitution and the memory
    /// message never reach the session.
    pub(super) fn build_normal_provider_request(
        &self,
        state: &RunDispatchState,
        system_context: &str,
    ) -> OrdinaryRequest {
        let remote_compaction = matches!(
            self.provider.capabilities().remote_compaction,
            RemoteCompactionSupport::ResponsesV2
        )
        .then(|| self.session.remote_compaction())
        .flatten()
        .filter(|checkpoint| checkpoint.provider == self.options.provider_name);
        let mut messages = if remote_compaction.is_some() {
            self.session.post_remote_compaction_messages()
        } else {
            self.session.model_messages()
        };
        apply_tool_result_overlay(&mut messages, &state.tool_result_overlay);
        messages = otto_core::model::project_input_provenance(messages);
        // Message counts before the request-local memory message is inserted:
        // the prefixes ending before the last two user messages recur in the
        // next requests, which lack that message and any overlay text.
        let mut cache_boundaries: Vec<usize> = messages
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, message)| message.role == Role::User)
            .map(|(index, _)| {
                index
                    .checked_sub(1)
                    .filter(|previous| messages[*previous].context_type == "input_origin")
                    .unwrap_or(index)
            })
            .filter(|index| *index > 0)
            .take(2)
            .collect();
        cache_boundaries.reverse();
        let memory_message = super::memory_retraction::memory_request_text(
            &state.memory_context,
            &state.retraction_context,
        );
        let memory_index = if memory_message.is_empty() {
            None
        } else {
            let current_user = messages
                .iter()
                .rposition(|message| message.role == Role::User)
                .unwrap_or(messages.len());
            // Keep the provider-only label immediately adjacent to its input.
            // The request-local runtime memory must not inherit human attribution.
            let insertion = current_user
                .checked_sub(1)
                .filter(|index| messages[*index].context_type == "input_origin")
                .unwrap_or(current_user);
            messages.insert(
                insertion,
                Message {
                    role: Role::User,
                    blocks: vec![Block::text(memory_message)],
                    ..Message::default()
                },
            );
            Some(insertion)
        };
        let mut tools = self.tools.definitions();
        let memory_report_offered = state
            .live_recall
            .as_ref()
            .is_some_and(|recall| !recall.records.is_empty())
            && memory_index.is_some()
            && !state.memory_report_only
            && !state.memory_record_ids.is_empty()
            && !tools
                .iter()
                .any(|tool| tool.name == memory::live::REPORT_TOOL);
        if memory_report_offered {
            tools.push(memory::live::report_tool());
        }
        let goals_enabled = tools.iter().any(|tool| tool.name == "manage_goal");
        if let Some(context) = self.goal_context(state.goal_correction.is_queued(), goals_enabled) {
            // The snapshot is rebuilt for every request and moves behind each
            // new tool result, so no later request contains it. Name the
            // persisted prefix before it as a boundary; the Claude encoder
            // then leaves the trailing request-local message without a
            // breakpoint, which would only pay a cache write that is never read.
            if !messages.is_empty() && cache_boundaries.last() != Some(&messages.len()) {
                cache_boundaries.push(messages.len());
            }
            messages.push(context);
        }
        let request = Request {
            model: self.options.model.clone(),
            system_prompt: append_system_context(
                &append_system_context(&self.options.system_prompt, system_context),
                Self::goal_policy(goals_enabled),
            ),
            thinking: self.options.thinking.clone(),
            messages,
            tools,
            cache_key: self.options.cache_key.clone(),
            remote_compaction,
            request_remote_compaction: false,
            cache_boundaries,
        };
        // A remote checkpoint supersedes any older local one, and the request
        // carries only its tail, so the local checkpoint's first message id
        // cannot anchor the estimate there.
        let latest = request
            .remote_compaction
            .is_none()
            .then(|| self.session.latest_compaction())
            .flatten();
        let estimate = otto_context_estimate::estimate_request(&request, latest.as_ref());
        OrdinaryRequest {
            request,
            estimate,
            memory_index,
            memory_report_offered,
        }
    }
}
