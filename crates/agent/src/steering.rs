//! Turn-bound text accepted while a run is active.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use otto_core::inbox::{Notification, NotificationKind};
use otto_core::mailbox::Mailbox;

const MAX_MESSAGES: usize = 16;
const MAX_BYTES: usize = 32_000;
const MAX_HISTORY: usize = 32;
/// Losses held for the frontend to report. A run can discard at most
/// [`MAX_MESSAGES`] at once; the bound only protects a frontend that never
/// asks.
const MAX_DISCARDED: usize = MAX_MESSAGES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitError {
    Inactive,
    Empty,
    TooLong,
    Full,
    /// The durable copy definitely could not be saved; the guidance was not accepted.
    NotPersisted,
    /// The durable commit could not be confirmed. The guidance remains queued
    /// in memory and may be delivered; clients should retry only with the same
    /// input id.
    CommitUnknown,
}

/// Why [`Steering::interrupt_step`] refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptError {
    /// No run is active.
    Inactive,
    /// The active run has no queued guidance to deliver.
    NoGuidance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Delivered,
    Withdrawn,
    Discarded,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Message {
    pub id: u64,
    pub text: String,
    pub status: Status,
    /// The stable input id the delivered user message carries: the client's
    /// `request_id`, or `steer:<turn id>:<n>`. Empty for a run without a turn
    /// id (tests and sessions without a journal).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_provenance: Option<otto_core::model::InputProvenance>,
}

#[derive(Default)]
struct State {
    generation: u64,
    next_id: u64,
    active: bool,
    accepting: bool,
    messages: VecDeque<Message>,
    history: VecDeque<Message>,
    /// Guidance a run end discarded and no frontend has reported yet, so a
    /// canceled or failed turn never drops the user's words in silence.
    discarded: VecDeque<Message>,
    /// The `otto.turn` id of the active run; empty when it has none.
    turn: String,
    /// The interrupted turn whose journaled guidance this run restored.
    restored: Option<String>,
    /// The cancellation token of the step the active run is executing, while
    /// one is registered ([`Run::arm`]).
    step: Option<CancellationToken>,
    /// A step interrupt was requested and its guidance is still queued, so the
    /// next registered step token is cancelled at once.
    interrupt_pending: bool,
}

/// Transient FIFO for messages bound to one active run. Messages remain
/// observable for the run even after delivery, but are never persisted unless
/// delivery reaches the agent loop.
///
/// Guidance a run end finds undelivered is discarded — it never reaches a
/// later run — and the frontend reports that loss through
/// [`Steering::take_discarded`], so an interrupted turn cannot make the user's
/// words vanish without a word.
///
/// With a journal ([`Steering::set_journal`]), accepted guidance is also kept
/// in a durable mailbox, scoped to the run's `otto.turn` id. Every way a run
/// ends removes it again; only process loss leaves it, for the automatic
/// resume of that same turn (`Steering::begin_turn`) to deliver.
#[derive(Default)]
pub struct Steering {
    state: Mutex<State>,
    journal: OnceLock<Arc<dyn Mailbox>>,
}

impl Steering {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Installs the durable journal. A later call is ignored.
    pub fn set_journal(&self, journal: Arc<dyn Mailbox>) {
        let _ = self.journal.set(journal);
    }

    /// Removes the journal entry for `input_id`, if any.
    fn forget_result(&self, input_id: &str) -> Result<(), otto_core::mailbox::MailboxError> {
        let Some(journal) = self.journal.get() else {
            return Ok(());
        };
        if input_id.is_empty() {
            return Ok(());
        }
        for entry in journal.queued() {
            if entry.notification.id == input_id {
                journal.ack(entry.seq)?;
                break;
            }
        }
        Ok(())
    }

    fn forget(&self, input_id: &str) {
        let _ = self.forget_result(input_id);
    }

    /// Removes every journal entry scoped to `turn`.
    fn forget_turn(&self, turn: &str) {
        let Some(journal) = self.journal.get() else {
            return;
        };
        for entry in journal.queued() {
            if entry.notification.scope == turn {
                let _ = journal.ack(entry.seq);
            }
        }
    }

    /// Acknowledges a delivered message: its journal entry is no longer
    /// needed once the session holds it.
    pub fn delivered(&self, message: &Message) {
        self.forget(&message.input_id);
    }

    /// The current run's ticket, if it still accepts guidance.
    pub fn ticket(&self) -> Option<u64> {
        let state = self.lock();
        (state.active && state.accepting).then_some(state.generation)
    }

    /// Queues guidance for the current run.
    pub fn submit(&self, text: &str) -> Result<Message, SubmitError> {
        let Some(ticket) = self.ticket() else {
            return Err(SubmitError::Inactive);
        };
        self.submit_for(ticket, text)
    }

    /// Queues guidance only for the exact run identified by `ticket`.
    pub fn submit_for(&self, ticket: u64, text: &str) -> Result<Message, SubmitError> {
        self.submit_input(ticket, text, None)
    }

    /// [`Self::submit_for`] with the client's `request_id` as the input id.
    /// Guidance whose input id is already queued or delivered in this run is
    /// not queued again; the earlier message is returned.
    pub fn submit_input(
        &self,
        ticket: u64,
        text: &str,
        request_id: Option<&str>,
    ) -> Result<Message, SubmitError> {
        self.submit_input_with_provenance(ticket, text, request_id, None)
    }

    pub fn submit_input_with_provenance(
        &self,
        ticket: u64,
        text: &str,
        request_id: Option<&str>,
        provenance: Option<otto_core::model::InputProvenance>,
    ) -> Result<Message, SubmitError> {
        if text.len() > MAX_BYTES {
            return Err(SubmitError::TooLong);
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(SubmitError::Empty);
        }
        let mut state = self.lock();
        if !state.active || !state.accepting || state.generation != ticket {
            return Err(SubmitError::Inactive);
        }
        if let Some(request_id) = request_id
            && let Some(existing) = state
                .history
                .iter()
                .chain(state.messages.iter())
                .find(|message| message.input_id == request_id)
        {
            return Ok(existing.clone());
        }
        if state.messages.len() >= MAX_MESSAGES {
            return Err(SubmitError::Full);
        }
        state.next_id = state.next_id.wrapping_add(1);
        let input_id = match request_id {
            Some(request_id) => request_id.to_owned(),
            None if state.turn.is_empty() => String::new(),
            None => format!("steer:{}:{}", state.turn, state.next_id),
        };
        let message = Message {
            id: state.next_id,
            text: text.to_owned(),
            status: Status::Queued,
            input_id,
            input_provenance: provenance.map(|mut origin| {
                origin.delivery = otto_core::model::InputDelivery::Steering;
                origin
            }),
        };
        if let Some(journal) = self.journal.get()
            && !state.turn.is_empty()
        {
            match journal.enqueue(Notification {
                kind: Some(NotificationKind::UserMessage),
                text: message.text.clone(),
                id: message.input_id.clone(),
                scope: state.turn.clone(),
                input_provenance: message.input_provenance,
                ..Notification::default()
            }) {
                Ok(_) => {}
                Err(error) if error.commit_unknown() => {
                    state.messages.push_back(message);
                    return Err(SubmitError::CommitUnknown);
                }
                Err(_) => return Err(SubmitError::NotPersisted),
            }
        }
        state.messages.push_back(message.clone());
        Ok(message)
    }

    /// Lists current-run messages. Queued messages may be withdrawn; all other
    /// statuses are historical facts for this transient run.
    pub fn messages(&self) -> Vec<Message> {
        let state = self.lock();
        state
            .history
            .iter()
            .chain(state.messages.iter())
            .cloned()
            .collect()
    }

    /// Requests that the active run stop its current step and deliver the
    /// queued guidance inside the same turn. Cancels the registered step token
    /// if one is registered; otherwise the next `Run::arm` cancels its token
    /// at once. Returns the number of queued messages.
    pub fn interrupt_step(&self) -> Result<usize, InterruptError> {
        let mut state = self.lock();
        if !state.active {
            return Err(InterruptError::Inactive);
        }
        if state.messages.is_empty() {
            return Err(InterruptError::NoGuidance);
        }
        state.interrupt_pending = true;
        if let Some(step) = &state.step {
            step.cancel();
        }
        Ok(state.messages.len())
    }

    /// Removes and returns the guidance the last run end discarded, oldest
    /// first. The frontend that owns the run reports each loss exactly once,
    /// which is why this drains instead of reading: a discard that no one
    /// reports is a loss the user never learns about.
    pub fn take_discarded(&self) -> Vec<Message> {
        self.lock().discarded.drain(..).collect()
    }

    /// Withdraws exactly one undelivered message from the active run. The
    /// transient message remains queued when its durable removal fails.
    pub fn withdraw(&self, id: u64) -> Result<Option<Message>, otto_core::mailbox::MailboxError> {
        let mut state = self.lock();
        if !state.active {
            return Ok(None);
        }
        let Some(index) = state.messages.iter().position(|message| message.id == id) else {
            return Ok(None);
        };
        self.forget_result(&state.messages[index].input_id)?;
        let mut message = state.messages.remove(index).expect("located message");
        message.status = Status::Withdrawn;
        push_history(&mut state.history, message.clone());
        if state.messages.is_empty() {
            // Nothing is left to deliver, so a requested interrupt has no
            // purpose; the next step runs.
            state.interrupt_pending = false;
        }
        Ok(Some(message))
    }

    #[cfg(test)]
    pub(super) fn begin(self: &Arc<Self>) -> Run {
        self.begin_turn("", None)
    }

    /// Starts accepting guidance for the run of turn `turn`. When the run
    /// resumes an interrupted turn (`resumes`), journaled guidance that turn
    /// never received is queued first, in order. Journal entries of any other
    /// turn are stale (their turn ended or will not resume) and are removed.
    pub(super) fn begin_turn(self: &Arc<Self>, turn: &str, resumes: Option<&str>) -> Run {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        state.active = true;
        state.accepting = true;
        state.messages.clear();
        state.history.clear();
        state.turn = turn.to_owned();
        state.restored = resumes.map(str::to_owned);
        state.step = None;
        state.interrupt_pending = false;
        if let Some(journal) = self.journal.get() {
            for entry in journal.queued() {
                let scope = entry.notification.scope.as_str();
                if !turn.is_empty() && resumes == Some(scope) {
                    state.next_id = state.next_id.wrapping_add(1);
                    let message = Message {
                        id: state.next_id,
                        text: entry.notification.text,
                        status: Status::Queued,
                        input_id: entry.notification.id,
                        input_provenance: entry.notification.input_provenance,
                    };
                    state.messages.push_back(message);
                } else if scope != turn {
                    let _ = journal.ack(entry.seq);
                }
            }
        }
        Run {
            steering: Arc::clone(self),
            ticket: state.generation,
        }
    }
}

fn push_history(history: &mut VecDeque<Message>, message: Message) {
    history.push_back(message);
    if history.len() > MAX_HISTORY {
        history.pop_front();
    }
}

/// The active run's admission guard. Dropping it marks undelivered text as
/// discarded rather than allowing it to wake a later run, and hands that loss
/// to [`Steering::take_discarded`] for the frontend to report.
pub(super) struct Run {
    steering: Arc<Steering>,
    ticket: u64,
}

impl Run {
    /// Registers the cancellation token of the step about to run, so a step
    /// interrupt can cancel it. An interrupt requested earlier whose guidance
    /// is still queued cancels `token` at once.
    pub(super) fn arm(&self, token: &CancellationToken) {
        let mut state = self.steering.lock();
        if !state.active || state.generation != self.ticket {
            return;
        }
        if state.interrupt_pending {
            if state.messages.is_empty() {
                state.interrupt_pending = false;
            } else {
                token.cancel();
            }
        }
        state.step = Some(token.clone());
    }

    /// Unregisters the step token; a later interrupt waits for the next
    /// [`Self::arm`].
    pub(super) fn disarm(&self) {
        let mut state = self.steering.lock();
        if state.generation == self.ticket {
            state.step = None;
        }
    }

    pub(super) fn drain(&self) -> Vec<Message> {
        let mut state = self.steering.lock();
        if !state.active || state.generation != self.ticket {
            return Vec::new();
        }
        state.interrupt_pending = false;
        let drained: Vec<_> = state.messages.drain(..).collect();
        for message in &drained {
            let mut delivered = message.clone();
            delivered.status = Status::Delivered;
            push_history(&mut state.history, delivered);
        }
        drained
    }

    /// Atomically consumes pending text or closes acceptance before success.
    pub(super) fn take_or_close(&self) -> Option<Vec<Message>> {
        let mut state = self.steering.lock();
        if !state.active || state.generation != self.ticket {
            return None;
        }
        state.interrupt_pending = false;
        if state.messages.is_empty() {
            state.accepting = false;
            None
        } else {
            let drained: Vec<_> = state.messages.drain(..).collect();
            for message in &drained {
                let mut delivered = message.clone();
                delivered.status = Status::Delivered;
                push_history(&mut state.history, delivered);
            }
            Some(drained)
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let mut state = self.steering.lock();
        let ended =
            (state.generation == self.ticket).then(|| (state.turn.clone(), state.restored.take()));
        if state.active && state.generation == self.ticket {
            let discarded: Vec<_> = state.messages.drain(..).collect();
            for message in discarded {
                let message = Message {
                    status: Status::Discarded,
                    ..message
                };
                state.discarded.push_back(message.clone());
                if state.discarded.len() > MAX_DISCARDED {
                    state.discarded.pop_front();
                }
                push_history(&mut state.history, message);
            }
            state.active = false;
            state.accepting = false;
            state.step = None;
            state.interrupt_pending = false;
        }
        drop(state);
        // Every way a run ends discards its undelivered guidance, journal
        // included; only process loss skips this drop.
        if let Some((turn, restored)) = ended {
            if !turn.is_empty() {
                self.steering.forget_turn(&turn);
            }
            if let Some(restored) = restored {
                self.steering.forget_turn(&restored);
            }
        }
    }
}

#[cfg(test)]
#[path = "steering_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "steering/provenance_tests.rs"]
mod provenance_tests;
