//! Turn lifecycle, refresh and surface queries.

use super::*;

pub(super) const LOCAL_STATUS_SURFACE: u64 = u64::MAX - 1;

impl App {
    /// Startup-only synchronous refresh; event loops use the backend request.
    pub(crate) fn refresh_tasks(&mut self, backend: &Backend<'_>) {
        if let Backend::Local(controller) = backend {
            self.apply_local_status(backend::local_status(controller));
        }
    }

    pub(crate) fn poll_local_status(&mut self) {
        if !self.attached
            && self.connected
            && self.session_changes.is_empty()
            && !self
                .pending
                .iter()
                .any(|(surface, _)| *surface == LOCAL_STATUS_SURFACE)
        {
            self.enqueue(LOCAL_STATUS_SURFACE, Request::LocalStatus);
        }
    }

    pub(super) fn apply_local_status(&mut self, status: backend::LocalStatus) -> bool {
        if (
            status.info.workspace.as_str(),
            status.info.session_id.as_str(),
        ) != (self.info.workspace.as_str(), self.info.session_id.as_str())
        {
            return false;
        }
        let mut changed = self.tasks != status.tasks || self.skill_names != status.skill_names;
        self.tasks = status.tasks;
        self.report_outstanding_subagents();
        self.skill_names = status.skill_names;
        if !self.busy() {
            let mut new_count = 0;
            for id in status.unresolved_input_ids {
                if !self.queued_input.contains_id(&id)
                    && !self.pinned_inputs.contains(&id)
                    && self.noticed_unresolved_inputs.insert((
                        self.info.workspace.clone(),
                        self.info.session_id.clone(),
                        id,
                    ))
                {
                    new_count += 1;
                }
            }
            if new_count > 0 {
                self.push_system(format!(
                    "Unconfirmed input delivery: {new_count}. Use /inputs for details; /recover <id> restores a draft only (never automatically replayed)."
                ));
                changed = true;
            }
        }
        // Live usage comes from wire events, not a potentially older snapshot.
        if !self.busy() {
            changed |= self.usage != status.info.usage || self.info != status.info;
            self.usage = status.info.usage;
            self.info = status.info;
        } else {
            changed |= self.info.recorded_usage != status.info.recorded_usage;
            self.info.recorded_usage = status.info.recorded_usage;
            changed |= self.info.approval_mode != status.info.approval_mode
                || self.info.approval_settings != status.info.approval_settings
                || self.info.local_commands != status.info.local_commands;
            self.info.approval_mode = status.info.approval_mode;
            self.info.approval_settings = status.info.approval_settings;
            self.info.local_commands = status.info.local_commands;
        }
        if changed {
            entries::project_local_commands(&mut self.entries, &self.info.local_commands);
        }
        changed
    }
    /// Reports the queued or running tasks of the `tasks` snapshot already in
    /// memory (the same statuses the sub-agent panel shows): no lock, query or
    /// allocation. Called wherever `tasks` is replaced.
    pub(crate) fn report_outstanding_subagents(&mut self) {
        use otto_subagent::tasks::TaskStatus;
        let outstanding = self
            .tasks
            .iter()
            .filter(|task| matches!(task.status, TaskStatus::Queued | TaskStatus::Running))
            .count();
        self.program_status.subagents(outstanding);
    }
    pub(super) fn invalidate_local_status(&mut self) {
        if let Some(generation) = self.generations.get_mut(&LOCAL_STATUS_SURFACE) {
            *generation = generation.wrapping_add(1);
        }
    }
    pub(crate) fn enable_program_status<B: ratatui::backend::Backend>(&mut self) {
        // TestBackend and other headless backends never emit terminal control bytes.
        if std::any::type_name::<B>()
            == std::any::type_name::<ratatui::backend::CrosstermBackend<std::io::Stdout>>()
        {
            self.program_status.enable();
        }
    }
    /// Reports the local session file as the resume command when it changed.
    /// Called from the loops that own the terminal, so the sequence never
    /// interleaves with a frame.
    pub(crate) fn report_program_resume(&mut self, backend: &Backend<'_>) {
        if let Backend::Local(controller) = backend
            && self.program_resume.is_active()
        {
            let path = controller.session_file_path();
            self.program_resume
                .observe(&mut std::io::stdout().lock(), &path);
        }
    }

    /// Reports the resume command again after the process regained the terminal.
    pub(crate) fn report_program_resume_again(&mut self, backend: &Backend<'_>) {
        if let Backend::Local(controller) = backend
            && self.program_resume.is_active()
        {
            let path = controller.session_file_path();
            self.program_resume
                .observe_again(&mut std::io::stdout().lock(), &path);
        }
    }

    /// Withdraws the resume command: the user ended the program.
    pub(crate) fn end_program_resume(&mut self) {
        self.program_resume.end(&mut std::io::stdout().lock());
    }
    pub fn start_turn(&mut self) {
        self.invalidate_local_status();
        self.report_program_status(crate::osc7501::State::Working);
        self.start_operation("waiting for model");
        self.model_since = self.busy_since;
    }
    pub(crate) fn report_program_status(&mut self, state: crate::osc7501::State) {
        self.program_status.set(state);
    }
    pub(crate) fn start_operation(&mut self, phase: &str) {
        let now = Instant::now();
        self.busy_since = Some(now);
        self.model_since = None;
        self.phase = (phase.into(), now);
        self.retry_event = None;
    }
    pub fn end_turn(&mut self) {
        close_streams(&mut self.entries);
        self.invalidate_local_status();
        self.busy_since = None;
        self.full_repaint = true;
        self.finish_steering();
    }
    pub(crate) fn finish_turn(&mut self, completion: crate::osc7501::Completion) {
        self.end_turn();
        self.program_status.finish(completion);
    }

    /// A turn end is the last moment tracked guidance can be resolved. Guidance
    /// still tracked here never reached the model, so the text goes back into an
    /// empty composer for the user to resend. The loss itself is stated by the
    /// runtime's own `agent_steering` notice: the TUI adds no claim of its own
    /// that could contradict it.
    fn finish_steering(&mut self) {
        self.pending_steers
            .retain(|message| message.status == otto_agent::steering::Status::Delivered);
        self.steering_generation = None;
        let Some(steer) = self.queued_steer.take() else {
            self.recalling_steer = None;
            return;
        };
        if self.composer.input.is_empty() {
            self.composer.set_input(&steer.text);
        }
        self.recalling_steer = None;
        self.resolve_steering(&steer);
        self.refresh_steering();
    }
    pub(crate) fn has_writes(&self) -> bool {
        !self.writes.is_empty()
    }
    pub fn busy(&self) -> bool {
        self.busy_since.is_some()
    }
    pub fn thinking(&self) -> Option<TurnStatus> {
        let turn_elapsed = self.busy_since?.elapsed();
        let mut phase = self
            .retry_event
            .as_ref()
            .and_then(|e| {
                otto_transcript_view::phase_at(
                    e,
                    self.phase.1.elapsed().as_millis().min(u64::MAX as u128) as u64,
                )
            })
            .unwrap_or_else(|| self.phase.0.clone());
        if !self.attached
            && let Some(start) = self.model_since
        {
            phase.push_str(&format!(" · LLM {:.1}s", start.elapsed().as_secs_f64()));
        }
        Some(TurnStatus {
            phase,
            turn_elapsed,
        })
    }
    pub fn refresh(&mut self, backend: &Backend<'_>) -> Ticket {
        let old = (self.info.workspace.clone(), self.info.session_id.clone());
        let (mut entries, usage) = entries::entries_from_history(&backend.history());
        entries::project_local_commands(&mut entries, &backend.info().local_commands);
        let info = backend.info();
        if old == (info.workspace.clone(), info.session_id.clone()) {
            for entry in &mut entries {
                if entry.tool_done
                    && entry.operation_id.is_some()
                    && let Some(previous) = self.entries.iter().find(|previous| {
                        previous.tool_done && previous.operation_id == entry.operation_id
                    })
                {
                    entry.tool_elapsed = previous.tool_elapsed;
                }
            }
        }
        let same_session = old == (info.workspace.clone(), info.session_id.clone());
        if !same_session {
            self.last_llm = None;
            self.program_status.set(crate::osc7501::State::Idle);
        }
        if same_session
            && self.scroll.is_some()
            && entries
                .iter()
                .filter(|entry| entry.kind == Some(EntryKind::User))
                .count()
                > self
                    .entries
                    .iter()
                    .filter(|entry| entry.kind == Some(EntryKind::User))
                    .count()
        {
            self.new_messages = true;
        }
        if same_session {
            let mut added_users: HashMap<String, usize> = HashMap::new();
            for entry in entries
                .iter()
                .filter(|entry| entry.kind == Some(EntryKind::User))
            {
                *added_users.entry(entry.raw.clone()).or_default() += 1;
            }
            for entry in self
                .entries
                .iter()
                .filter(|entry| entry.kind == Some(EntryKind::User))
            {
                if let Some(count) = added_users.get_mut(&entry.raw) {
                    *count = count.saturating_sub(1);
                }
            }
            self.pending_steers.retain(|message| {
                if let Some(count) = added_users.get_mut(&message.text)
                    && *count > 0
                {
                    *count -= 1;
                    self.delivered_steers.insert(message.id);
                    return false;
                }
                true
            });
        }
        if same_session {
            crate::tui::approval_display::retain(&mut entries, &self.entries);
            crate::tui::live_recall::retain(&mut entries, &self.entries);
            // Recovery records are not canonical history, but their complete
            // bodies must remain visible until the scope changes. Reconcile by
            // identity, never by text (identical submissions are distinct).
            for entry in &self.entries {
                if !entry.input_id.is_empty()
                    && entry.id == format!("input-{}", entry.input_id)
                    && !entries.iter().any(|saved| saved.input_id == entry.input_id)
                {
                    entries.push(entry.clone());
                }
            }
        }
        self.entries = entries;
        if !same_session {
            self.cache_breakdown_complete = (usage != Usage::default()).then_some(false);
        }
        self.usage = usage;
        self.info = info;
        self.observer
            .reset_scope(&self.info.workspace, &self.info.session_id);
        if !same_session {
            if self.recall_prompt_batch() {
                self.push_system("Prompt restored to the draft after switching sessions.");
            }
            self.draft_images.clear();
            self.follow_bottom();
        }
        // Same-session history may precede a foreign turn's input. Only the
        // actual added rows above reconcile projections; unmatched deliveries
        // must survive until their row or notification arrives.
        self.invalidate_reads();
        if old != (self.info.workspace.clone(), self.info.session_id.clone()) {
            self.surfaces.clear();
            // The run that owned the tracked guidance ended with the session.
            self.queued_steer = None;
            self.queued_input.clear();
            self.pinned_inputs.clear();
            self.pending_steers.clear();
            self.delivered_steers.clear();
            self.new_messages = false;
            self.awaiting_user_echo = None;
            self.optimistic_user_echo = None;
            self.recalling_steer = None;
            self.composer.reseed(prompt_history(&self.entries));
        }
        self.refresh_steering()
    }
    pub(crate) fn invalidate_reads(&mut self) {
        self.steering_generation = None;
        self.pending.clear();
        for generation in self.generations.values_mut() {
            *generation = generation.wrapping_add(1);
        }
    }
    pub(crate) fn refresh_info(&mut self, backend: &Backend<'_>) {
        let info = backend.info();
        if (info.workspace.as_str(), info.session_id.as_str())
            != (self.info.workspace.as_str(), self.info.session_id.as_str())
        {
            return;
        }
        self.info = info;
        entries::project_local_commands(&mut self.entries, &self.info.local_commands);
        self.usage = self.info.usage;
    }
    pub(crate) fn push_system(&mut self, text: impl Into<String>) {
        self.entries.push(Entry {
            id: format!("system-{}", self.entries.len()),
            kind: Some(EntryKind::System),
            raw: text.into(),
            ..Entry::default()
        });
        self.new_messages = self.scroll.is_some();
    }

    pub(crate) fn has_surface(&self) -> bool {
        self.surfaces.top().is_some()
    }
    pub(crate) fn active_view(&self) -> Option<View> {
        let surface = self.surfaces.top()?;
        let mut view = surface.model.view();
        if let Some(error) = &surface.state.error {
            view.loading = false;
            view.error = Some(error.clone());
            if surface.model.retry().is_some() {
                view.actions.push(interaction::Action {
                    id: "otto:retry".into(),
                    label: "Retry".into(),
                    enabled: self.connected && !surface.state.pending,
                    reason: surface
                        .state
                        .pending
                        .then(|| "operation outcome unknown".into()),
                    ..Default::default()
                });
            }
        }
        if !self.connected {
            for action in &mut view.actions {
                if action.enabled {
                    action.enabled = false;
                    action.reason = Some("TUI disconnected".into());
                }
            }
        }
        if view.document.is_empty()
            && let Some(id) = surface.state.selected_row.as_ref()
            && let Some(row) = view.rows.iter().find(|r| &r.id == id)
        {
            view.document = row.detail.clone();
        }
        Some(view)
    }
}
