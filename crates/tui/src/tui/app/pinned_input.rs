//! Inputs shown above the composer until their text is part of the transcript.
//!
//! An input submitted while a turn runs is not a transcript entry. It moves
//! through the phases of [`InputPhase`]; the transcript entry is appended when
//! the `user_message` event carrying its input id arrives.

use super::queued_input::{QueuedInput, QueuedItem};
use super::*;

/// Where a pinned input is on its way into the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputPhase {
    /// Waiting in [`QueuedInput`] for the next turn.
    Queued,
    /// Taken from the queue for a turn; its `user_message` has not arrived.
    Sending,
    /// The turn ended without delivery evidence and the input was not re-queued.
    Uncertain,
}

/// One row above the composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PinnedRow {
    pub(crate) phase: InputPhase,
    /// `None` for slash commands, which have no durable input record.
    pub(crate) input_id: Option<String>,
    pub(crate) text: String,
}

/// How the turn that took a [`InputPhase::Sending`] input ended for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendOutcome {
    /// The session holds the input.
    Delivered,
    /// The input is waiting in the queue again.
    Requeued,
    /// No delivery evidence and not queued.
    Uncertain,
}

/// The phase of an input that has left the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Sending,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HeldInput {
    input_id: String,
    text: String,
    phase: Held,
    local_admission: bool,
}

/// Inputs that left the queue and are not yet in the transcript, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PinnedInputs(Vec<HeldInput>);

impl PinnedInputs {
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.0.iter().any(|held| held.input_id == id)
    }
    pub(super) fn has_local_admission(&self) -> bool {
        self.0.iter().any(|held| held.local_admission)
    }
    pub(super) fn start_admitting(&mut self, input_id: String, text: String) {
        self.start_sending(input_id, text);
        self.0.last_mut().expect("just inserted").local_admission = true;
    }
    /// Keep an existing admission visible without inventing delivery evidence.
    pub(super) fn admission_unconfirmed(&mut self, id: &str) {
        if let Some(held) = self.0.iter_mut().find(|held| held.input_id == id) {
            held.phase = Held::Uncertain;
        }
    }
    /// Queued -> Sending.
    pub(crate) fn start_sending(&mut self, input_id: String, text: String) {
        self.remove(&input_id);
        self.0.push(HeldInput {
            input_id,
            text,
            phase: Held::Sending,
            local_admission: false,
        });
    }
    /// Ends the Sending phase of `id` when its turn has ended. An input whose
    /// turn started has no Sending row any more; without delivery evidence it
    /// gets an Uncertain row from `text`. Returns the text of a Sending row
    /// removed as delivered, for the caller to append to the transcript.
    pub(crate) fn settle(&mut self, id: &str, text: &str, outcome: SendOutcome) -> Option<String> {
        let sending = self
            .0
            .iter()
            .any(|held| held.input_id == id && held.phase == Held::Sending);
        match outcome {
            SendOutcome::Uncertain => {
                if let Some(held) = self.0.iter_mut().find(|held| held.input_id == id) {
                    held.phase = Held::Uncertain;
                } else {
                    self.0.push(HeldInput {
                        input_id: id.to_owned(),
                        text: text.to_owned(),
                        phase: Held::Uncertain,
                        local_admission: false,
                    });
                }
                None
            }
            SendOutcome::Delivered if sending => self.remove(id),
            SendOutcome::Requeued if sending => {
                self.remove(id);
                None
            }
            SendOutcome::Delivered | SendOutcome::Requeued => None,
        }
    }
    /// Removes the row of `id` in any phase and returns its text.
    pub(crate) fn remove(&mut self, id: &str) -> Option<String> {
        let index = self.0.iter().position(|held| held.input_id == id)?;
        Some(self.0.remove(index).text)
    }
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
    /// Uncertain rows, then Sending rows, then the queue in queue order.
    pub(crate) fn rows(&self, queued: &QueuedInput) -> Vec<PinnedRow> {
        let held = |phase: Held, shown: InputPhase| {
            self.0
                .iter()
                .filter(move |held| held.phase == phase)
                .map(move |held| PinnedRow {
                    phase: shown,
                    input_id: Some(held.input_id.clone()),
                    text: held.text.clone(),
                })
        };
        held(Held::Uncertain, InputPhase::Uncertain)
            .chain(held(Held::Sending, InputPhase::Sending))
            .chain(queued.items().filter_map(|item| match item {
                QueuedItem::None => None,
                QueuedItem::Command(text) | QueuedItem::Prompt(text) => Some(PinnedRow {
                    phase: InputPhase::Queued,
                    input_id: None,
                    text: text.clone(),
                }),
                QueuedItem::LocalPrompt { text, input_id } => Some(PinnedRow {
                    phase: InputPhase::Queued,
                    input_id: Some(input_id.clone()),
                    text: text.clone(),
                }),
            }))
            .collect()
    }
}

impl App {
    /// Ends the Sending phase of `id` when its turn has ended.
    pub(crate) fn settle_pinned_input(
        &mut self,
        id: &str,
        text: &str,
        outcome: SendOutcome,
        label: String,
    ) {
        if let Some(text) = self.pinned_inputs.settle(id, text, outcome) {
            self.append_delivered_input(id, text, label);
        }
    }
    /// The turn started with `id`: the Sending row leaves the banner and the
    /// transcript entry is appended, directly before the turn's output.
    pub(crate) fn begin_pinned_input_turn(&mut self, id: &str, text: &str, label: String) {
        self.pinned_inputs.remove(id);
        self.append_delivered_input(id, text.to_owned(), label);
    }
    /// Appends the transcript entry of a delivered input at the end.
    pub(crate) fn append_delivered_input(&mut self, id: &str, text: String, label: String) {
        let entry_id = format!("input-{id}");
        if self.entries.iter().any(|entry| entry.id == entry_id) {
            return;
        }
        self.entries.push(Entry {
            id: entry_id,
            input_id: id.to_owned(),
            kind: Some(EntryKind::User),
            raw: text,
            input_label: label,
            ..Entry::default()
        });
    }
}

#[cfg(test)]
mod tests;
