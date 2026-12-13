//! The queue of notifications delivered into the next provider request.
//!
//! A subagent task pushes its terminal result or a progress report here; a
//! parent pushes a message for a child, and a frontend can queue user input
//! for a running turn. The agent drains the queue at safe checkpoints and
//! persists user input as user messages and every other item as context.
//!
//! Ownership: the queue is shared. Producers hold an `Arc<Inbox>` and the agent
//! holds another. Nothing takes ownership of the items until they are removed.
//!
//! Concurrency: every method locks an internal mutex and is safe to call from
//! any task. Change callbacks run after the lock is released, so they may call
//! back into the inbox without deadlocking; they must not panic. The
//! persistence hook (see [`Inbox::set_persist`]) runs while the lock is held,
//! so mutations become visible only after their durable outcome is known.
//!
//! A poisoned lock is recovered rather than reported, because losing queued
//! notifications is worse than continuing with the queue a panicking producer
//! left behind. Persistence, capacity and malformed-snapshot failures are
//! reported explicitly.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde::{Deserialize, Serialize};

use crate::model::Usage;

/// Why a notification was pushed. This selects the context type and, for the
/// parent-facing runner, the rendered text format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    /// A task reached a terminal state.
    TaskFinished,
    /// A running task reported progress.
    TaskReport,
    /// A message addressed to this agent.
    Message,
    /// User input submitted while this agent is already running.
    UserMessage,
}

impl NotificationKind {
    /// The `NotificationKind` string, as it appears in persisted sessions.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TaskFinished => "task_finished",
            Self::TaskReport => "task_report",
            Self::Message => "message",
            Self::UserMessage => "user_message",
        }
    }
}

/// One item queued for delivery into the next provider request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    pub task_id: String,
    pub kind: Option<NotificationKind>,
    pub text: String,
    pub usage: Option<Usage>,
    /// True only when every provider report behind `usage` included the
    /// cached-input-token breakdown. Meaningless without `usage`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cached_input_tokens_present: bool,
    /// The stable input id the delivered message carries (see
    /// [`crate::model::Message::input_id`]). Empty for an in-memory
    /// notification without one; a durable mailbox assigns one on enqueue.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// The `otto.turn` id a turn-scoped input belongs to; empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_provenance: Option<crate::model::InputProvenance>,
}

/// Maximum entries accepted by one mailbox snapshot.
pub const MAX_MAILBOX_ENTRIES: usize = 4096;
/// Maximum UTF-8 bytes in one notification's string fields.
pub const MAX_MAILBOX_ENTRY_BYTES: usize = 16 * 1024 * 1024;
/// Maximum UTF-8 bytes in all notification string fields in one mailbox.
pub const MAX_MAILBOX_TOTAL_BYTES: usize = 64 * 1024 * 1024;

/// The durable outcome of a persistence operation that did not report success.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PersistError {
    /// The durable representation definitely did not change.
    #[error("before commit: {reason}")]
    BeforeCommit { reason: String },
    /// The durable representation may have changed; retry is required to
    /// converge it with the retained in-memory state.
    #[error("commit status unknown: {reason}")]
    CommitUnknown { reason: String },
}

impl PersistError {
    pub fn before(reason: impl Into<String>) -> Self {
        Self::BeforeCommit {
            reason: reason.into(),
        }
    }

    pub fn unknown(reason: impl Into<String>) -> Self {
        Self::CommitUnknown {
            reason: reason.into(),
        }
    }
}

impl From<String> for PersistError {
    fn from(reason: String) -> Self {
        Self::before(reason)
    }
}

impl From<&str> for PersistError {
    fn from(reason: &str) -> Self {
        Self::before(reason)
    }
}

/// A mailbox operation that could not be completed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MailboxError {
    #[error("mailbox persistence failed: {0}")]
    Persist(#[from] PersistError),
    #[error("mailbox capacity exceeded: {reason}")]
    Capacity { reason: String },
    #[error("mailbox sequence space exhausted")]
    SequenceExhausted,
    #[error("invalid mailbox snapshot: {reason}")]
    InvalidSnapshot { reason: String },
}

impl MailboxError {
    pub fn definitely_not_committed(&self) -> bool {
        matches!(self, Self::Persist(PersistError::BeforeCommit { .. }))
    }

    pub fn commit_unknown(&self) -> bool {
        matches!(self, Self::Persist(PersistError::CommitUnknown { .. }))
    }
}

impl Notification {
    /// The `Message.context_type` a delivered notification is persisted and
    /// emitted under.
    pub fn context_type(&self) -> &'static str {
        if self.kind == Some(NotificationKind::Message) {
            "parent_message"
        } else {
            "task_notification"
        }
    }
}

/// A notification plus the sequence number it was pushed with. Sequence
/// numbers are unique within one inbox and increase with every push; a
/// reloaded inbox continues counting after the highest number it loaded
/// (see [`Inbox::load`]). Delivery removes an item by sequence number
/// instead of by position, so a push that lands during delivery is neither
/// lost nor reordered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    #[serde(flatten)]
    pub notification: Notification,
}

#[derive(Default)]
struct State {
    items: Vec<Entry>,
    next_seq: u64,
}

#[derive(Default)]
struct ListenerState {
    next_id: u64,
    callbacks: BTreeMap<u64, Arc<dyn Fn() + Send + Sync>>,
}

/// Removes one mailbox change listener when dropped.
pub struct MailboxSubscription {
    listeners: Weak<Mutex<ListenerState>>,
    id: Option<u64>,
}

impl MailboxSubscription {
    pub fn detached() -> Self {
        Self {
            listeners: Weak::new(),
            id: None,
        }
    }
}

impl Drop for MailboxSubscription {
    fn drop(&mut self) {
        let (Some(listeners), Some(id)) = (self.listeners.upgrade(), self.id.take()) else {
            return;
        };
        listeners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .callbacks
            .remove(&id);
    }
}

/// The signature [`Inbox::set_persist`] takes. The error distinguishes a
/// definite pre-commit failure from an uncertain durable outcome.
pub type PersistHook = Box<dyn Fn(&[Entry]) -> Result<(), PersistError> + Send + Sync>;

/// The signature [`Inbox::set_id_source`] takes.
pub type IdSource = Box<dyn Fn() -> String + Send + Sync>;

/// A first-in first-out queue of notifications.
#[derive(Default)]
pub struct Inbox {
    state: Mutex<State>,
    listeners: Arc<Mutex<ListenerState>>,
    on_change: Option<Box<dyn Fn() + Send + Sync>>,
    /// Set at most once, before the inbox is shared with producers. Runs
    /// under the state lock on every mutation; see the module documentation.
    persist: OnceLock<PersistHook>,
    /// Set at most once; gives an id to a notification enqueued without one.
    id_source: OnceLock<IdSource>,
}

impl std::fmt::Debug for Inbox {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Inbox")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl Inbox {
    /// Creates an empty inbox.
    ///
    /// `on_change`, when given, runs after every `push`, after a `drain` that
    /// removed items, after a `remove`/`remove_seq` that removed an item, and
    /// after a `load` that seeded at least one entry. It runs without the
    /// lock held. Frontends use it to wake a waiting turn.
    pub fn new(on_change: Option<Box<dyn Fn() + Send + Sync>>) -> Self {
        Self {
            state: Mutex::new(State::default()),
            listeners: Arc::new(Mutex::new(ListenerState::default())),
            on_change,
            persist: OnceLock::new(),
            id_source: OnceLock::new(),
        }
    }

    /// Installs the persistence hook. It is called with the full, current
    /// item list, in queue order, under the state lock, after every mutation.
    /// A later call is ignored: only the first hook installed takes effect.
    /// Call this, and [`Self::load`] if there is a file to restore, before
    /// sharing the inbox with any producer.
    pub fn set_persist(&self, hook: PersistHook) {
        let _ = self.persist.set(hook);
    }

    /// Seeds the inbox from previously persisted entries, in file order, and
    /// continues sequence numbering after the highest one loaded. For use
    /// once, right after construction and before any push. It validates the
    /// complete snapshot but never runs the persistence hook, because it
    /// restores exactly what is already on disk. A non-empty load signals one
    /// change so a frontend also sees entries restored before it subscribed.
    pub fn load(&self, entries: Vec<Entry>) -> Result<(), MailboxError> {
        validate_snapshot(&entries)?;
        let loaded_any = !entries.is_empty();
        let next_seq = match entries.iter().map(|entry| entry.seq).max() {
            Some(highest) => highest
                .checked_add(1)
                .ok_or(MailboxError::SequenceExhausted)?,
            None => 0,
        };
        {
            let mut state = self.lock();
            state.next_seq = next_seq;
            state.items = entries;
        }
        if loaded_any {
            self.notify();
        }
        Ok(())
    }

    /// Installs the source of ids for notifications enqueued without one.
    /// A later call is ignored. Without a source such a notification keeps
    /// an empty id and is delivered at least once.
    pub fn set_id_source(&self, source: IdSource) {
        let _ = self.id_source.set(source);
    }

    /// Appends a notification to the back of the queue, ignoring a
    /// persistence failure. Producers that can report one use
    /// [`Self::enqueue`].
    pub fn push(&self, notification: Notification) {
        let _ = self.enqueue(notification);
    }

    /// Appends a notification to the back of the queue and returns its
    /// sequence number. A notification whose non-empty id is already queued
    /// is not added again; the queued entry's sequence number is returned.
    /// A definite pre-commit failure is never made visible. If commit status
    /// is unknown, the entry remains visible so retries converge toward
    /// at-least-once delivery instead of falsely reporting that nothing was
    /// queued.
    pub fn enqueue(&self, mut notification: Notification) -> Result<u64, MailboxError> {
        let mut notify = false;
        let result = {
            let mut state = self.lock();
            if notification.id.is_empty()
                && let Some(source) = self.id_source.get()
            {
                notification.id = source();
            }
            if !notification.id.is_empty()
                && let Some(existing) = state
                    .items
                    .iter()
                    .find(|entry| entry.notification.id == notification.id)
            {
                let seq = existing.seq;
                return self.persist(&state.items).map(|()| seq).map_err(Into::into);
            }
            validate_append(&state.items, &notification)?;
            let seq = state.next_seq;
            let next_seq = seq.checked_add(1).ok_or(MailboxError::SequenceExhausted)?;
            state.items.push(Entry { seq, notification });
            match self.persist(&state.items) {
                Ok(()) => {
                    state.next_seq = next_seq;
                    notify = true;
                    Ok(seq)
                }
                Err(error @ PersistError::CommitUnknown { .. }) => {
                    state.next_seq = next_seq;
                    notify = true;
                    Err(error.into())
                }
                Err(error @ PersistError::BeforeCommit { .. }) => {
                    state.items.pop();
                    Err(error.into())
                }
            }
        };
        if notify {
            self.notify();
        }
        result
    }

    /// Atomically appends a batch in order. Definite failure exposes none of
    /// the new entries; commit-unknown retains the complete batch.
    pub fn enqueue_batch(
        &self,
        notifications: Vec<Notification>,
    ) -> Result<Vec<u64>, MailboxError> {
        if notifications.is_empty() {
            return Ok(Vec::new());
        }
        let mut notify = false;
        let result = {
            let mut state = self.lock();
            let original_len = state.items.len();
            let original_next = state.next_seq;
            let mut next_seq = state.next_seq;
            let mut sequences = Vec::with_capacity(notifications.len());
            let prepared = (|| -> Result<(), MailboxError> {
                for mut notification in notifications {
                    if notification.id.is_empty()
                        && let Some(source) = self.id_source.get()
                    {
                        notification.id = source();
                    }
                    if !notification.id.is_empty()
                        && let Some(existing) = state
                            .items
                            .iter()
                            .find(|entry| entry.notification.id == notification.id)
                    {
                        sequences.push(existing.seq);
                        continue;
                    }
                    validate_append(&state.items, &notification)?;
                    let seq = next_seq;
                    next_seq = seq.checked_add(1).ok_or(MailboxError::SequenceExhausted)?;
                    state.items.push(Entry { seq, notification });
                    sequences.push(seq);
                }
                Ok(())
            })();
            if let Err(error) = prepared {
                state.items.truncate(original_len);
                state.next_seq = original_next;
                return Err(error);
            }
            let added = state.items.len() != original_len;
            match self.persist(&state.items) {
                Ok(()) => {
                    state.next_seq = next_seq;
                    notify = added;
                    Ok(sequences)
                }
                Err(error @ PersistError::CommitUnknown { .. }) => {
                    state.next_seq = next_seq;
                    notify = added;
                    Err(error.into())
                }
                Err(error @ PersistError::BeforeCommit { .. }) => {
                    state.items.truncate(original_len);
                    state.next_seq = original_next;
                    Err(error.into())
                }
            }
        };
        if notify {
            self.notify();
        }
        result
    }

    /// Returns every queued notification in push order and empties the queue
    /// only after the empty state is durable.
    pub fn drain(&self) -> Result<Vec<Notification>, MailboxError> {
        let items = {
            let mut state = self.lock();
            if state.items.is_empty() {
                return Ok(Vec::new());
            }
            let items = std::mem::take(&mut state.items);
            if let Err(error) = self.persist(&state.items) {
                state.items = items;
                return Err(error.into());
            }
            items
        };
        self.notify();
        Ok(items.into_iter().map(|entry| entry.notification).collect())
    }

    /// Removes and returns the first notification with this task id and kind
    /// only after the changed queue is durable.
    pub fn remove(
        &self,
        task_id: &str,
        kind: NotificationKind,
    ) -> Result<Option<Notification>, MailboxError> {
        let removed = {
            let mut state = self.lock();
            let Some(index) = state.items.iter().position(|entry| {
                entry.notification.task_id == task_id && entry.notification.kind == Some(kind)
            }) else {
                return Ok(None);
            };
            let removed = state.items.remove(index);
            if let Err(error) = self.persist(&state.items) {
                state.items.insert(index, removed);
                return Err(error.into());
            }
            removed
        };
        self.notify();
        Ok(Some(removed.notification))
    }

    /// Removes the entry with this sequence number, if it is still queued,
    /// only after the changed queue is durable. Delivery uses this, rather
    /// than draining or removing by position, so a notification pushed while
    /// delivery is in progress stays queued in order instead of being skipped
    /// or delivered twice.
    pub fn remove_seq(&self, seq: u64) -> Result<Option<Notification>, MailboxError> {
        let removed = {
            let mut state = self.lock();
            let Some(index) = state.items.iter().position(|entry| entry.seq == seq) else {
                return Ok(None);
            };
            let removed = state.items.remove(index);
            if let Err(error) = self.persist(&state.items) {
                state.items.insert(index, removed);
                return Err(error.into());
            }
            removed
        };
        self.notify();
        Ok(Some(removed.notification))
    }

    /// The number of queued notifications.
    pub fn len(&self) -> usize {
        self.lock().items.len()
    }

    /// Whether the queue holds nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Copies queued notifications without draining them.
    pub fn snapshot(&self) -> Vec<Notification> {
        self.lock()
            .items
            .iter()
            .map(|entry| entry.notification.clone())
            .collect()
    }

    /// Copies queued entries, sequence numbers included, without draining
    /// them. Delivery reads the queue this way, then removes each entry by
    /// sequence number once its append has returned.
    pub fn queued(&self) -> Vec<Entry> {
        self.lock().items.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Calls the persistence hook, if any. The caller holds the state lock.
    fn persist(&self, items: &[Entry]) -> Result<(), PersistError> {
        match self.persist.get() {
            Some(hook) => hook(items),
            None => Ok(()),
        }
    }

    /// Independent session notification signal, including without child tasks.
    /// The returned guard unregisters the callback when dropped.
    pub fn on_change(&self, callback: Box<dyn Fn() + Send + Sync>) -> MailboxSubscription {
        let callback = Arc::from(callback);
        let id = {
            let mut listeners = self
                .listeners
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let id = listeners.next_id;
            listeners.next_id = listeners.next_id.wrapping_add(1);
            listeners.callbacks.insert(id, callback);
            id
        };
        MailboxSubscription {
            listeners: Arc::downgrade(&self.listeners),
            id: Some(id),
        }
    }

    #[cfg(test)]
    fn listener_count(&self) -> usize {
        self.listeners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .callbacks
            .len()
    }

    fn notify(&self) {
        let listeners: Vec<_> = self
            .listeners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .callbacks
            .values()
            .cloned()
            .collect();
        for callback in listeners {
            callback();
        }
        if let Some(on_change) = &self.on_change {
            on_change();
        }
    }
}

fn notification_bytes(notification: &Notification) -> usize {
    notification.task_id.len()
        + notification.text.len()
        + notification.id.len()
        + notification.scope.len()
}

fn validate_append(items: &[Entry], notification: &Notification) -> Result<(), MailboxError> {
    if items.len() >= MAX_MAILBOX_ENTRIES {
        return Err(MailboxError::Capacity {
            reason: format!("at most {MAX_MAILBOX_ENTRIES} entries are allowed"),
        });
    }
    let entry_bytes = notification_bytes(notification);
    if entry_bytes > MAX_MAILBOX_ENTRY_BYTES {
        return Err(MailboxError::Capacity {
            reason: format!("one entry may contain at most {MAX_MAILBOX_ENTRY_BYTES} bytes"),
        });
    }
    let current = items.iter().try_fold(0_usize, |total, entry| {
        total.checked_add(notification_bytes(&entry.notification))
    });
    if current
        .and_then(|total| total.checked_add(entry_bytes))
        .is_none_or(|total| total > MAX_MAILBOX_TOTAL_BYTES)
    {
        return Err(MailboxError::Capacity {
            reason: format!("queued text may contain at most {MAX_MAILBOX_TOTAL_BYTES} bytes"),
        });
    }
    Ok(())
}

fn validate_snapshot(entries: &[Entry]) -> Result<(), MailboxError> {
    if entries.len() > MAX_MAILBOX_ENTRIES {
        return Err(MailboxError::InvalidSnapshot {
            reason: format!("more than {MAX_MAILBOX_ENTRIES} entries"),
        });
    }
    let mut sequences = HashSet::with_capacity(entries.len());
    let mut ids = HashSet::with_capacity(entries.len());
    let mut previous_sequence = None;
    let mut total = 0_usize;
    for entry in entries {
        if !sequences.insert(entry.seq) {
            return Err(MailboxError::InvalidSnapshot {
                reason: format!("duplicate sequence {}", entry.seq),
            });
        }
        if previous_sequence.is_some_and(|previous| previous >= entry.seq) {
            return Err(MailboxError::InvalidSnapshot {
                reason: format!("sequence {} is not strictly increasing", entry.seq),
            });
        }
        previous_sequence = Some(entry.seq);
        if !entry.notification.id.is_empty() && !ids.insert(entry.notification.id.as_str()) {
            return Err(MailboxError::InvalidSnapshot {
                reason: format!("duplicate input id {}", entry.notification.id),
            });
        }
        let bytes = notification_bytes(&entry.notification);
        if bytes > MAX_MAILBOX_ENTRY_BYTES {
            return Err(MailboxError::InvalidSnapshot {
                reason: format!(
                    "entry {} exceeds {MAX_MAILBOX_ENTRY_BYTES} bytes",
                    entry.seq
                ),
            });
        }
        total = total
            .checked_add(bytes)
            .ok_or_else(|| MailboxError::InvalidSnapshot {
                reason: "payload size overflow".into(),
            })?;
        if total > MAX_MAILBOX_TOTAL_BYTES {
            return Err(MailboxError::InvalidSnapshot {
                reason: format!("queued text exceeds {MAX_MAILBOX_TOTAL_BYTES} bytes"),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
