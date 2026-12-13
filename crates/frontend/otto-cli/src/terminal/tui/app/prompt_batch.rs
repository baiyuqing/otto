//! Quiet window for plain text submitted at the local, idle composer.

use super::*;
use tokio::time::Instant;

const QUIET_WINDOW: Duration = Duration::from_secs(1);

pub(super) struct PromptBatch {
    text: String,
    deadline: Instant,
}

impl PromptBatch {
    fn new(text: String, now: Instant) -> Self {
        Self {
            text,
            deadline: now + QUIET_WINDOW,
        }
    }

    fn append(&mut self, text: &str, now: Instant) {
        self.text.push_str("\n\n");
        self.text.push_str(text);
        self.deadline = now + QUIET_WINDOW;
    }
}

impl App {
    fn can_batch_prompt(&self) -> bool {
        !self.attached && !self.busy() && !self.has_writes() && !self.queued_input.is_queued()
    }

    pub(super) fn buffer_prompt(
        &mut self,
        text: &str,
        controller: &Controller,
        now: Instant,
    ) -> bool {
        if !self.can_batch_prompt()
            || text.trim().is_empty()
            || text.starts_with('/')
            || controller.pending_approval().is_some()
        {
            return false;
        }
        self.composer.clear_for_submission();
        self.composer_notice = None;
        self.scroll = None;
        self.new_messages = false;
        match &mut self.prompt_batch {
            Some(batch) => batch.append(text, now),
            None => self.prompt_batch = Some(PromptBatch::new(text.to_owned(), now)),
        }
        true
    }

    pub(in crate::terminal::tui) fn has_prompt_batch(&self) -> bool {
        self.prompt_batch.is_some()
    }

    pub(in crate::terminal::tui) fn prompt_batch_deadline(
        &self,
        controller: &Controller,
    ) -> Option<Instant> {
        let batch = self.prompt_batch.as_ref()?;
        (self.can_batch_prompt() && !self.has_surface() && controller.pending_approval().is_none())
            .then_some(batch.deadline)
    }

    pub(in crate::terminal::tui) fn flush_prompt_batch(
        &mut self,
        controller: &Controller,
        now: Instant,
    ) -> Option<Action> {
        if now < self.prompt_batch_deadline(controller)? {
            return None;
        }
        let info = controller.info();
        if info.workspace != self.info.workspace || info.session_id != self.info.session_id {
            self.recall_prompt_batch();
            self.push_system("Unsent messages restored to the draft after switching sessions.");
            return None;
        }
        let batch = self.prompt_batch.take()?;
        let delivery = otto_core::model::InputDelivery::Direct;
        let Some(input_id) = self.prepare_local_text(controller, &batch.text, delivery) else {
            self.restore_batch_text(batch.text);
            return None;
        };
        self.composer.remember(&batch.text);
        self.scroll = None;
        self.new_messages = false;
        self.awaiting_user_echo = Some(batch.text.clone());
        self.optimistic_user_echo = Some(batch.text.clone());
        Some(Action::LocalPrompt {
            text: batch.text,
            input_id,
            delivery,
        })
    }

    pub(super) fn recall_prompt_batch(&mut self) -> bool {
        let Some(batch) = self.prompt_batch.take() else {
            return false;
        };
        self.restore_batch_text(batch.text);
        true
    }

    fn restore_batch_text(&mut self, mut text: String) {
        if !self.composer.input.is_empty() {
            text.push_str("\n\n");
            text.extend(self.composer.input.iter().copied());
        }
        self.composer.set_input(&text);
    }
}

#[cfg(test)]
mod tests;
