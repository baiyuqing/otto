//! Otto's shared mailbox contract.
//!
//! A mailbox is a FIFO queue of agent notifications. Producers enqueue a
//! [`Notification`]; a consumer obtains a stable [`Entry`] snapshot and
//! acknowledges each entry by sequence number *after* its durable effect has
//! completed. This gives the consumer at-least-once delivery: a failed effect
//! leaves that entry, and every later entry, visible for a later attempt.
//!
//! The contract deliberately does not claim distributed leasing, delayed retry
//! or exactly-once delivery. Those require a durable backend with a consumer
//! ownership protocol and are extension concerns, not properties an in-memory
//! mailbox can truthfully offer.
//!
//! `otto-core` owns this I/O-free port and payload semantics. Native runtime
//! code owns adapter construction and persistence. The bundled [`Inbox`]
//! implementation is the default in-memory adapter; it exists for backwards
//! compatibility while consumers migrate to this port.

use std::fmt::Debug;

pub use crate::inbox::{
    Entry, IdSource, Inbox, MailboxError, MailboxSubscription, Notification, NotificationKind,
    PersistError, PersistHook,
};

/// A synchronous FIFO notification port.
///
/// All methods are safe for concurrent callers. `queued` returns a point-in-
/// time ordered snapshot. Consumers must call `ack` only after their durable
/// effect succeeds; acknowledging an entry that is already absent is harmless.
/// A failed acknowledgement retains the entry for retry. `remove` supports
/// domain cancellation of a pending notification.
pub trait Mailbox: Debug + Send + Sync {
    /// Observe changes independently of any subagent registry. Callbacks run
    /// without the mailbox lock, may reenter it, and must not panic. Dropping
    /// the returned subscription unregisters the callback. Adapters may ignore
    /// this when their host supplies a separate wake path.
    fn on_change(&self, _callback: Box<dyn Fn() + Send + Sync>) -> MailboxSubscription {
        MailboxSubscription::detached()
    }
    /// Appends a notification after every notification already visible and
    /// returns its sequence number. A notification whose non-empty `id` is
    /// already queued is not added again. A durable adapter assigns an id to
    /// a notification without one. A definite pre-commit failure exposes no
    /// new entry; a commit-unknown failure retains the entry for convergence.
    fn enqueue(&self, notification: Notification) -> Result<u64, MailboxError>;
    /// Atomically appends a batch in order. A definite failure exposes none
    /// of its new entries.
    fn enqueue_batch(&self, notifications: Vec<Notification>) -> Result<Vec<u64>, MailboxError>;
    /// Enqueues and ignores the reported outcome, for background producers
    /// with no caller to report it to. A definite pre-commit failure is not
    /// visible; a commit-unknown entry remains queued for at-least-once delivery.
    fn push(&self, notification: Notification) {
        let _ = self.enqueue(notification);
    }
    /// Returns the current ordered delivery candidates without claiming them.
    fn queued(&self) -> Vec<Entry>;
    /// Acknowledges one delivery after its effect is durable. A persistence
    /// failure retains the entry.
    fn ack(&self, sequence: u64) -> Result<Option<Notification>, MailboxError>;
    /// Atomically removes and returns every visible notification in FIFO order.
    /// A persistence failure retains the complete queue.
    fn drain(&self) -> Result<Vec<Notification>, MailboxError>;
    /// Removes the first notification matching a domain identity. A
    /// persistence failure retains the entry.
    fn remove(
        &self,
        task_id: &str,
        kind: NotificationKind,
    ) -> Result<Option<Notification>, MailboxError>;
    /// Copies notifications without their transport sequence numbers.
    fn snapshot(&self) -> Vec<Notification>;
    /// Returns the number of notifications currently visible.
    fn len(&self) -> usize;
    /// Whether no notification is currently visible.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Restores and validates a complete ordered snapshot before producers
    /// receive the mailbox. Durable adapters use this only during construction.
    fn load(&self, entries: Vec<Entry>) -> Result<(), MailboxError>;
}

impl Mailbox for Inbox {
    fn on_change(&self, callback: Box<dyn Fn() + Send + Sync>) -> MailboxSubscription {
        Inbox::on_change(self, callback)
    }
    fn enqueue(&self, notification: Notification) -> Result<u64, MailboxError> {
        Inbox::enqueue(self, notification)
    }

    fn enqueue_batch(&self, notifications: Vec<Notification>) -> Result<Vec<u64>, MailboxError> {
        Inbox::enqueue_batch(self, notifications)
    }

    fn queued(&self) -> Vec<Entry> {
        self.queued()
    }

    fn ack(&self, sequence: u64) -> Result<Option<Notification>, MailboxError> {
        self.remove_seq(sequence)
    }

    fn drain(&self) -> Result<Vec<Notification>, MailboxError> {
        self.drain()
    }

    fn remove(
        &self,
        task_id: &str,
        kind: NotificationKind,
    ) -> Result<Option<Notification>, MailboxError> {
        self.remove(task_id, kind)
    }

    fn snapshot(&self) -> Vec<Notification> {
        self.snapshot()
    }

    fn len(&self) -> usize {
        self.len()
    }

    fn load(&self, entries: Vec<Entry>) -> Result<(), MailboxError> {
        self.load(entries)
    }
}

/// The bundled in-memory mailbox adapter.
///
/// This alias names the default adapter without making callers depend on it;
/// application code should accept [`Mailbox`] instead.
pub type InMemoryMailbox = Inbox;

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(text: &str) -> Notification {
        Notification {
            text: text.into(),
            ..Notification::default()
        }
    }

    #[test]
    fn default_adapter_obeys_fifo_ack_contract() {
        let mailbox = InMemoryMailbox::default();
        Mailbox::enqueue(&mailbox, notification("first")).expect("enqueue");
        Mailbox::enqueue(&mailbox, notification("second")).expect("enqueue");
        let queued = mailbox.queued();
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[0].notification.text, "first");
        mailbox.ack(queued[0].seq).expect("ack");
        assert_eq!(mailbox.snapshot()[0].text, "second");
    }

    #[test]
    fn default_push_and_adapter_snapshot_expose_the_queued_notifications() {
        let mailbox = InMemoryMailbox::default();
        Mailbox::push(&mailbox, notification("first"));
        Mailbox::push(&mailbox, notification("second"));
        assert_eq!(Mailbox::len(&mailbox), 2);
        assert_eq!(
            Mailbox::snapshot(&mailbox),
            vec![notification("first"), notification("second")]
        );
        assert_eq!(mailbox.queued().len(), 2);
    }
}
