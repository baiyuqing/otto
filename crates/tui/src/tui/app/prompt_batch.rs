//! Already submitted local text awaiting the first model call.

use super::*;
use otto_controller::DelayedPrompt;
use otto_core::model::InputDelivery;
use tokio::time::Instant;

const UNDO_WINDOW: Duration = Duration::from_secs(1);

pub(super) struct PromptBatch {
    submission: DelayedPrompt,
    text: String,
    deadline: Instant,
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
        let info = controller.info();
        if info.workspace != self.info.workspace || info.session_id != self.info.session_id {
            self.show_composer_notice("Session changed; input was not submitted. Draft retained.");
            return true;
        }
        let result = if let Some(batch) = &mut self.prompt_batch {
            let combined = format!("{}\n\n{text}", batch.text);
            batch
                .submission
                .replace_text(&combined)
                .map(|()| batch.text = combined)
        } else {
            controller.prepare_delayed_prompt(text).map(|submission| {
                self.prompt_batch = Some(PromptBatch {
                    submission,
                    text: text.to_owned(),
                    deadline: now + UNDO_WINDOW,
                });
            })
        };
        if let Err(error) = result {
            self.push_system(format!(
                "Input not submitted; original draft retained. {error}"
            ));
            return true;
        }
        let batch = self.prompt_batch.as_ref().expect("submission succeeded");
        let id = &batch.submission.id;
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.input_id == *id) {
            entry.raw.clone_from(&batch.text);
        } else {
            self.entries.push(Entry {
                id: format!("input-{id}"),
                input_id: id.clone(),
                kind: Some(EntryKind::User),
                raw: batch.text.clone(),
                input_label: format!("[{id}] Submitted · waiting for model"),
                ..Entry::default()
            });
        }
        self.composer.clear_for_submission();
        self.composer_notice = None;
        self.scroll = None;
        self.new_messages = false;
        true
    }

    pub(in crate::tui) fn has_prompt_batch(&self) -> bool {
        self.prompt_batch.is_some()
    }

    pub(in crate::tui) fn prompt_batch_deadline(&self, controller: &Controller) -> Option<Instant> {
        let batch = self.prompt_batch.as_ref()?;
        (!self.busy() && !self.has_writes() && controller.pending_approval().is_none())
            .then_some(batch.deadline)
    }

    pub(in crate::tui) fn flush_prompt_batch(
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
            return None;
        }
        let batch = self.prompt_batch.take()?;
        self.composer.remember(&batch.text);
        self.awaiting_user_echo = Some(batch.text.clone());
        Some(Action::LocalPrompt {
            text: batch.text,
            input_id: batch.submission.id.clone(),
            delivery: InputDelivery::Direct,
        })
    }

    pub(in crate::tui) fn recall_prompt_batch(&mut self) -> bool {
        let Some(batch) = self.prompt_batch.take() else {
            return false;
        };
        if let Err(error) = batch.submission.withdraw() {
            let id = &batch.submission.id;
            self.push_system(format!(
                "[{id}] Model call stopped, but withdrawal could not be recorded: {error}"
            ));
        } else {
            self.entries
                .retain(|entry| entry.input_id != batch.submission.id);
        }
        let mut text = batch.text;
        if !self.composer.input.is_empty() {
            text.push_str("\n\n");
            text.extend(self.composer.input.iter().copied());
        }
        self.composer.set_input(&text);
        true
    }
}

#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod tests;
