//! Per-session prompt slot of an attached session: ordinary-prompt admission
//! and the follow-up handles of `/queue`. Local sessions use the turn
//! scheduler of `otto_controller` instead (see `local_host.rs`); an attached
//! session's queue lives in `otto serve`.

use super::*;

impl PromptState {
    /// Readiness for ordinary admission: no prompt runs and no follow-up
    /// handle is open.
    fn is_idle(&self) -> bool {
        !self.has_activity() && self.followups.is_empty()
    }

    fn has_activity(&self) -> bool {
        !matches!(self.activity, PromptActivity::Idle)
    }

    fn active_token(&self) -> Option<&CancellationToken> {
        match &self.activity {
            PromptActivity::Idle => None,
            PromptActivity::Prompt(token) => Some(token),
        }
    }

    fn begin_prompt(&mut self, parent: &CancellationToken) -> Option<CancellationToken> {
        // A waiting command is ahead of any later ordinary prompt.
        if !self.is_idle() || !self.waiting_commands.is_empty() {
            return None;
        }
        let token = parent.child_token();
        self.activity = PromptActivity::Prompt(token.clone());
        Some(token)
    }

    fn end_activity(&mut self) {
        self.activity = PromptActivity::Idle;
    }

    /// Cancellation signals owners; only their completion releases activity.
    fn cancel_activity(&self) {
        if let Some(token) = self.active_token() {
            token.cancel();
        }
        for token in self.followups.values() {
            token.cancel();
        }
        for (_, token) in &self.waiting_commands {
            token.cancel();
        }
    }
}

impl PromptSlot {
    /// Installs a normal prompt only when no prompt or follow-up is active.
    pub(super) fn begin(&self, parent: &CancellationToken) -> Option<CancellationToken> {
        let mut state = self.state.lock().expect("prompt slot");
        state.begin_prompt(parent)
    }

    pub(super) fn end(&self) {
        self.state.lock().expect("prompt slot").end_activity();
        self.slot_changed.notify_waiters();
    }

    /// Signals the active prompt and every follow-up handle to stop. The
    /// owners release the slot when they finish.
    pub(super) fn cancel(&self) {
        self.state.lock().expect("prompt slot").cancel_activity();
    }

    pub(super) fn begin_followup(
        &self,
        parent: &CancellationToken,
    ) -> Result<(u64, CancellationToken), &'static str> {
        let mut state = self.state.lock().expect("prompt slot");
        let limit = ACP_QUEUE_LIMIT + if state.has_activity() { 0 } else { 1 };
        if state.followups.len() >= limit {
            return Err("queue is full (16 pending prompts)");
        }
        state.next_followup = state.next_followup.wrapping_add(1);
        if state.next_followup == 1 {
            state.next_followup_admission = 1;
        }
        let id = state.next_followup;
        let token = parent.child_token();
        state.followups.insert(id, token.clone());
        Ok((id, token))
    }

    pub(super) async fn wait_followup_admission(&self, id: u64) {
        loop {
            let mut changed = Box::pin(self.followup_changed.notified());
            changed.as_mut().enable();
            if self
                .state
                .lock()
                .expect("prompt slot")
                .next_followup_admission
                == id
            {
                return;
            }
            changed.await;
        }
    }

    pub(super) fn finish_followup_admission(&self, id: u64) {
        let mut state = self.state.lock().expect("prompt slot");
        if state.next_followup_admission == id {
            state.next_followup_admission = state.next_followup_admission.wrapping_add(1);
        }
        drop(state);
        self.followup_changed.notify_waiters();
    }

    pub(super) fn end_followup(&self, id: u64) {
        self.state
            .lock()
            .expect("prompt slot")
            .followups
            .remove(&id);
        self.slot_changed.notify_waiters();
    }

    /// Registers a slash command that waits for the slot. The entry is added
    /// here, in arrival order, so a `session/cancel` read next reaches it.
    pub(super) fn enqueue_command(
        self: &Arc<Self>,
        parent: &CancellationToken,
    ) -> Result<CommandWaiter, &'static str> {
        let mut state = self.state.lock().expect("prompt slot");
        if state.waiting_commands.len() >= ACP_QUEUE_LIMIT {
            return Err("too many commands are waiting (16)");
        }
        state.next_waiting_command = state.next_waiting_command.wrapping_add(1);
        let id = state.next_waiting_command;
        let token = parent.child_token();
        state.waiting_commands.push_back((id, token.clone()));
        Ok(CommandWaiter {
            slot: Arc::clone(self),
            id,
            token,
        })
    }

    fn remove_waiting_command(&self, id: u64) {
        let mut state = self.state.lock().expect("prompt slot");
        let before = state.waiting_commands.len();
        state.waiting_commands.retain(|(entry, _)| *entry != id);
        let removed = state.waiting_commands.len() != before;
        drop(state);
        if removed {
            self.slot_changed.notify_waiters();
        }
    }
}

/// A slash command waiting for the slot. Dropping it removes its entry and
/// wakes the other waiters, so a dropped task never blocks the list.
pub(super) struct CommandWaiter {
    slot: Arc<PromptSlot>,
    id: u64,
    token: CancellationToken,
}

impl CommandWaiter {
    /// Waits until the slot is idle and this command is first in the list,
    /// then installs it as the running prompt. `None` when the command was
    /// cancelled while it waited.
    pub(super) async fn acquire(self) -> Option<CancellationToken> {
        loop {
            // Created and enabled before the state check, so a change between
            // the check and the await is not lost.
            let mut changed = Box::pin(self.slot.slot_changed.notified());
            changed.as_mut().enable();
            if self.token.is_cancelled() {
                return None;
            }
            {
                let mut state = self.slot.state.lock().expect("prompt slot");
                let first = state
                    .waiting_commands
                    .front()
                    .is_some_and(|(id, _)| *id == self.id);
                if first && state.is_idle() {
                    state.waiting_commands.pop_front();
                    state.activity = PromptActivity::Prompt(self.token.clone());
                    drop(state);
                    // The next waiter is now first, though the slot is busy.
                    self.slot.slot_changed.notify_waiters();
                    return Some(self.token.clone());
                }
            }
            tokio::select! {
                () = changed => {}
                () = self.token.cancelled() => return None,
            }
        }
    }
}

impl Drop for CommandWaiter {
    fn drop(&mut self) {
        self.slot.remove_waiting_command(self.id);
    }
}
