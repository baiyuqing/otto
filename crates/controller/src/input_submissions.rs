//! Recoverable local submission intent, separate from proof of execution.
use super::Controller;
use otto_assembly::builder::SharedSession;
use otto_core::model::{
    Block, BlockType, InputDelivery, InputProvenance, InputSource, Message, Role,
};
use otto_redact::redactor::Redactor;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};

/// Recovery journal state for a grace-period prompt not yet handed to a model.
pub const WAITING_FOR_MODEL: &str = "waiting_for_model";
/// Identifies a display-only user message projected from a waiting prompt.
pub const DELAYED_PROMPT_CONTEXT_TYPE: &str = "otto.delayed_prompt";

#[derive(Clone, Serialize, Deserialize)]
pub struct Submission {
    pub id: String,
    pub session: String,
    pub workspace: String,
    pub text: String,
    pub provenance: InputProvenance,
    pub state: String,
}

impl fmt::Debug for Submission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Submission")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// A waiting local prompt, bound to the session in which it was prepared.
/// The frontend retains the raw text and hands it off through the usual input APIs.
pub struct DelayedPrompt {
    pub id: String,
    session: SharedSession,
    redactor: Redactor,
    journal_writes: Arc<Mutex<()>>,
}

impl fmt::Debug for DelayedPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DelayedPrompt")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl DelayedPrompt {
    /// Persists a redacted replacement under the same ID while still waiting.
    pub fn replace_text(&self, text: &str) -> Result<(), String> {
        self.update(|record| record.text = text.into())
    }

    /// Records withdrawal while still waiting. A session switch cannot redirect
    /// this write; if it closed the original journal, the write fails. Withdraw
    /// before switching a native session.
    pub fn withdraw(&self) -> Result<(), String> {
        self.update(|record| record.state = "withdrawn".into())
    }

    fn update(&self, change: impl FnOnce(&mut Submission)) -> Result<(), String> {
        let _write = lock_journal_writes(&self.journal_writes)?;
        let mut record = find_submission(&self.session, &self.id, &self.redactor)?;
        if record.state != WAITING_FOR_MODEL {
            return Err("prompt is no longer waiting for the model".into());
        }
        change(&mut record);
        save_submission(&self.session, &record, &self.redactor)
    }
}

impl Controller {
    pub fn input_submissions(&self) -> Result<Vec<Submission>, String> {
        let session = self.current_session_opt().ok_or("session is closed")?;
        read_submissions(&session).map_err(|error| self.builder.redact_error(&error, None))
    }

    pub fn prepare_input(&self, text: &str, delivery: InputDelivery) -> Result<Submission, String> {
        let session = self.current_session_opt().ok_or("session is closed")?;
        let record = submission(&session, text, delivery, "pending")?;
        let redactor = Redactor::new(&self.builder.secret_values(None));
        save_submission(&session, &record, &redactor)?;
        Ok(record)
    }

    /// Persists local prompt intent without adding a transcript message or
    /// starting a model turn. The frontend owns the timer and final delivery.
    pub fn prepare_delayed_prompt(&self, text: &str) -> Result<DelayedPrompt, String> {
        if !self.dynamic_content {
            return Err(super::PERSISTENCE_DISABLED.into());
        }
        let session = self.current_session_opt().ok_or("session is closed")?;
        let record = submission(&session, text, InputDelivery::Direct, WAITING_FOR_MODEL)?;
        let redactor = Redactor::new(&self.builder.secret_values(None));
        save_submission(&session, &record, &redactor)?;
        Ok(DelayedPrompt {
            id: record.id,
            session,
            redactor,
            journal_writes: Arc::clone(&self.input_journal_writes),
        })
    }

    pub fn update_input_submission(
        &self,
        id: &str,
        state: &str,
        delivery: Option<InputDelivery>,
    ) -> Result<(), String> {
        let session = self.current_session_opt().ok_or("session is closed")?;
        let redactor = Redactor::new(&self.builder.secret_values(None));
        let _write = lock_journal_writes(&self.input_journal_writes)?;
        let mut record = find_submission(&session, id, &redactor)?;
        record.state = state.into();
        if let Some(delivery) = delivery {
            record.provenance.delivery = delivery;
        }
        save_submission(&session, &record, &redactor)
    }
}

fn lock_journal_writes(lock: &Mutex<()>) -> Result<std::sync::MutexGuard<'_, ()>, String> {
    lock.lock()
        .map_err(|_| "input recovery write lock poisoned".into())
}

fn submission(
    session: &SharedSession,
    text: &str,
    delivery: InputDelivery,
    state: &str,
) -> Result<Submission, String> {
    let header = session.header();
    let mut provenance = InputProvenance::local(InputSource::Tui);
    provenance.delivery = delivery;
    Ok(Submission {
        id: otto_random::random_id().map_err(|error| error.to_string())?,
        session: header.id,
        workspace: header.workspace,
        text: text.into(),
        provenance,
        state: state.into(),
    })
}

fn read_submissions(session: &SharedSession) -> Result<Vec<Submission>, String> {
    let header = session.header();
    let mut records = Vec::new();
    let mut positions = HashMap::new();
    for encoded in session.handle().input_submission_events()? {
        let record: Submission = serde_json::from_str(&encoded)
            .map_err(|error| format!("read input recovery records: {error}"))?;
        if record.session != header.id || record.workspace != header.workspace {
            continue;
        }
        if let Some(&index) = positions.get(&record.id) {
            records[index] = record;
        } else {
            positions.insert(record.id.clone(), records.len());
            records.push(record);
        }
    }
    Ok(records)
}

fn find_submission(
    session: &SharedSession,
    id: &str,
    redactor: &Redactor,
) -> Result<Submission, String> {
    read_submissions(session)
        .map_err(|error| redactor.redact_record_text(&error))?
        .into_iter()
        .find(|record| record.id == id)
        .ok_or_else(|| "input ID is not in this session".into())
}

fn save_submission(
    session: &SharedSession,
    record: &Submission,
    redactor: &Redactor,
) -> Result<(), String> {
    let encoded = serde_json::to_string(record).map_err(|error| error.to_string())?;
    let safe = redactor.redact_record_json(&encoded);
    session
        .handle()
        .append_input_submissions(safe.get())
        .map_err(|error| {
            redactor.redact_record_text(&format!("save input recovery record: {error}"))
        })
}

pub(super) fn waiting_submissions(session: &SharedSession) -> Vec<Submission> {
    read_submissions(session)
        .unwrap_or_default()
        .into_iter()
        .filter(|record| record.state == WAITING_FOR_MODEL)
        .collect()
}

pub(super) fn project_waiting_submissions(messages: &mut Vec<Message>, waiting: Vec<Submission>) {
    if waiting.is_empty() {
        return;
    }
    let real_input_ids: HashSet<_> = messages
        .iter()
        .map(|message| message.input_id.as_str())
        .collect();
    let projected: Vec<_> = waiting
        .into_iter()
        .filter(|record| !real_input_ids.contains(record.id.as_str()))
        .map(|record| Message {
            id: record.id.clone(),
            input_id: record.id,
            role: Role::User,
            input_provenance: Some(InputProvenance::local(InputSource::Tui)),
            context_type: DELAYED_PROMPT_CONTEXT_TYPE.into(),
            blocks: vec![Block {
                block_type: BlockType::Text,
                text: record.text,
                ..Block::default()
            }],
            ..Message::default()
        })
        .collect();
    messages.extend(projected);
}
