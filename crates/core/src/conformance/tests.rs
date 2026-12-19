use super::*;
use crate::inbox::Inbox;
use crate::mailbox::MailboxError;

#[test]
fn inbox_keeps_the_mailbox_contract() {
    mailbox(&|| Arc::new(Inbox::default()), None).unwrap();
}

/// One way a mailbox breaks (or, for `RejectsEmptyText`, narrows) the
/// [`Mailbox`] contract. Every fault is applied to an otherwise correct
/// [`Inbox`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// `ack` removes nothing.
    IgnoresAck,
    /// `len` reports one entry more than `queued` holds.
    LenOffByOne,
    /// An id already queued is queued again unless the text is identical too.
    DedupsOnlyIdenticalText,
    /// A duplicate id is not queued again, but `enqueue` reports a sequence
    /// number other than the queued entry's.
    DuplicateReportsOtherSeq,
    /// `enqueue_batch` appends the batch in reverse order.
    BatchReversed,
    /// `drain` returns the queue but leaves it queued.
    DrainKeepsQueue,
    /// `remove` returns the first match but leaves it queued.
    RemoveKeepsEntry,
    /// `enqueue` reports a sequence number one lower than the one it assigned.
    EnqueueReportsPreviousSeq,
    /// `enqueue` refuses a notification with empty text. The contract does
    /// not require accepting empty text, so this mailbox still conforms.
    RejectsEmptyText,
}

#[derive(Debug)]
struct Faulty {
    fault: Fault,
    inner: Inbox,
}

impl Faulty {
    fn new(fault: Fault) -> Self {
        Self {
            fault,
            inner: Inbox::default(),
        }
    }

    fn fresh(fault: Fault) -> impl Fn() -> Arc<dyn Mailbox> {
        move || Arc::new(Self::new(fault)) as Arc<dyn Mailbox>
    }

    fn queued_with_id(&self, id: &str) -> Option<Entry> {
        self.inner
            .queued()
            .into_iter()
            .find(|entry| !id.is_empty() && entry.notification.id == id)
    }
}

impl Mailbox for Faulty {
    fn enqueue(&self, mut notification: Notification) -> Result<u64, MailboxError> {
        match self.fault {
            Fault::DedupsOnlyIdenticalText => {
                if self
                    .queued_with_id(&notification.id)
                    .is_some_and(|entry| entry.notification.text != notification.text)
                {
                    notification.id.push_str("-copy");
                }
            }
            Fault::DuplicateReportsOtherSeq => {
                if self.queued_with_id(&notification.id).is_some() {
                    return Mailbox::enqueue(&self.inner, notification).map(|seq| seq + 100);
                }
            }
            Fault::EnqueueReportsPreviousSeq => {
                return Mailbox::enqueue(&self.inner, notification)
                    .map(|seq| seq.saturating_sub(1));
            }
            Fault::RejectsEmptyText if notification.text.is_empty() => {
                return Err(MailboxError::Capacity {
                    reason: "empty text".into(),
                });
            }
            _ => {}
        }
        Mailbox::enqueue(&self.inner, notification)
    }
    fn enqueue_batch(
        &self,
        mut notifications: Vec<Notification>,
    ) -> Result<Vec<u64>, MailboxError> {
        if self.fault == Fault::BatchReversed {
            notifications.reverse();
        }
        if self.fault == Fault::RejectsEmptyText
            && notifications
                .iter()
                .any(|notification| notification.text.is_empty())
        {
            return Err(MailboxError::Capacity {
                reason: "empty text".into(),
            });
        }
        self.inner.enqueue_batch(notifications)
    }
    fn queued(&self) -> Vec<Entry> {
        self.inner.queued()
    }
    fn ack(&self, sequence: u64) -> Result<Option<Notification>, MailboxError> {
        if self.fault == Fault::IgnoresAck {
            return Ok(None);
        }
        Mailbox::ack(&self.inner, sequence)
    }
    fn drain(&self) -> Result<Vec<Notification>, MailboxError> {
        if self.fault == Fault::DrainKeepsQueue {
            return Ok(self.inner.snapshot());
        }
        self.inner.drain()
    }
    fn remove(
        &self,
        task_id: &str,
        kind: NotificationKind,
    ) -> Result<Option<Notification>, MailboxError> {
        if self.fault == Fault::RemoveKeepsEntry {
            return Ok(self.inner.snapshot().into_iter().find(|notification| {
                notification.task_id == task_id && notification.kind == Some(kind)
            }));
        }
        self.inner.remove(task_id, kind)
    }
    fn snapshot(&self) -> Vec<Notification> {
        self.inner.snapshot()
    }
    fn len(&self) -> usize {
        let len = self.inner.len();
        if self.fault == Fault::LenOffByOne {
            len + 1
        } else {
            len
        }
    }
    fn load(&self, entries: Vec<Entry>) -> Result<(), MailboxError> {
        self.inner.load(entries)
    }
}

fn failure_of(fault: Fault) -> Failure {
    mailbox(&Faulty::fresh(fault), None).expect_err("the faulty mailbox must fail")
}

fn failure(check: &'static str, detail: &str) -> Failure {
    Failure {
        check,
        detail: detail.into(),
    }
}

#[test]
fn a_mailbox_that_ignores_ack_fails_the_named_check() {
    assert_eq!(
        failure_of(Fault::IgnoresAck),
        failure(
            "mailbox.fifo",
            r#"ack or a later enqueue misplaced entries: ["a", "b", "c", "d"]"#
        )
    );
}

#[test]
fn a_len_that_disagrees_with_queued_fails_fifo() {
    assert_eq!(
        failure_of(Fault::LenOffByOne),
        failure("mailbox.fifo", "len disagrees with queued")
    );
}

#[test]
fn an_id_queued_again_with_new_text_fails_dedup() {
    // The dedup check retries id `a` with different text, because the
    // contract deduplicates by id alone.
    assert_eq!(
        failure_of(Fault::DedupsOnlyIdenticalText),
        failure("mailbox.dedup", "an id already queued was queued again")
    );
}

#[test]
fn a_duplicate_reporting_another_sequence_fails_dedup() {
    assert_eq!(
        failure_of(Fault::DuplicateReportsOtherSeq),
        failure("mailbox.dedup", "an id already queued was queued again")
    );
}

#[test]
fn a_batch_appended_out_of_order_fails_batch() {
    assert_eq!(
        failure_of(Fault::BatchReversed),
        failure(
            "mailbox.batch",
            r#"batch was not appended in order: ["a", "c", "b"]"#
        )
    );
}

#[test]
fn a_drain_that_keeps_the_queue_fails_drain() {
    assert_eq!(
        failure_of(Fault::DrainKeepsQueue),
        failure(
            "mailbox.drain",
            "drain did not atomically return the FIFO queue"
        )
    );
}

#[test]
fn a_remove_that_keeps_the_entry_fails_remove() {
    assert_eq!(
        failure_of(Fault::RemoveKeepsEntry),
        failure(
            "mailbox.remove",
            r#"remove did not take only the first match: ["a", "b", "c"]"#
        )
    );
}

#[test]
fn an_enqueue_after_load_must_number_above_the_highest_loaded_sequence() {
    // `load` restores sequences 5 and 9; the next enqueue is assigned 10 and
    // reported as 9, which is not above 9.
    assert_eq!(
        failure_of(Fault::EnqueueReportsPreviousSeq),
        failure("mailbox.load", "sequence numbering restarted at 9")
    );
}

#[test]
fn a_mailbox_that_refuses_empty_text_still_conforms() {
    // Every notification the checks enqueue carries non-empty text.
    mailbox(&Faulty::fresh(Fault::RejectsEmptyText), None).unwrap();
}

fn reload(old: Arc<dyn Mailbox>) -> Inbox {
    let inbox = Inbox::default();
    inbox.load(old.queued()).expect("load the old entries");
    inbox
}

#[test]
fn an_inbox_reloaded_from_its_entries_keeps_the_contract_across_reopen() {
    let reopen = |old: Arc<dyn Mailbox>| Arc::new(reload(old)) as Arc<dyn Mailbox>;
    mailbox(&|| Arc::new(Inbox::default()), Some(&reopen)).unwrap();
}

#[test]
fn a_reopen_that_loses_the_pending_entries_fails_reopen() {
    let reopen = |_old: Arc<dyn Mailbox>| Arc::new(Inbox::default()) as Arc<dyn Mailbox>;
    assert_eq!(
        mailbox(&|| Arc::new(Inbox::default()), Some(&reopen)).unwrap_err(),
        failure("mailbox.reopen", "pending entries changed: []")
    );
}

#[test]
fn a_reopened_mailbox_reporting_another_sequence_for_a_known_id_fails_reopen() {
    let reopen = |old: Arc<dyn Mailbox>| {
        Arc::new(Faulty {
            fault: Fault::DuplicateReportsOtherSeq,
            inner: reload(old),
        }) as Arc<dyn Mailbox>
    };
    assert_eq!(
        mailbox(&|| Arc::new(Inbox::default()), Some(&reopen)).unwrap_err(),
        failure(
            "mailbox.reopen",
            "a reopened mailbox queued a known id again"
        )
    );
}
