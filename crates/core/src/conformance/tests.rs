use super::*;
use crate::inbox::Inbox;

#[test]
fn inbox_keeps_the_mailbox_contract() {
    mailbox(&|| Arc::new(Inbox::default()), None).unwrap();
}

/// A mailbox that ignores acknowledgements fails `mailbox.fifo`.
#[derive(Debug, Default)]
struct IgnoresAck(Inbox);

impl Mailbox for IgnoresAck {
    fn enqueue(&self, notification: Notification) -> Result<u64, crate::mailbox::MailboxError> {
        Mailbox::enqueue(&self.0, notification)
    }
    fn enqueue_batch(
        &self,
        notifications: Vec<Notification>,
    ) -> Result<Vec<u64>, crate::mailbox::MailboxError> {
        self.0.enqueue_batch(notifications)
    }
    fn queued(&self) -> Vec<Entry> {
        self.0.queued()
    }
    fn ack(&self, _sequence: u64) -> Result<Option<Notification>, crate::mailbox::MailboxError> {
        Ok(None)
    }
    fn drain(&self) -> Result<Vec<Notification>, crate::mailbox::MailboxError> {
        self.0.drain()
    }
    fn remove(
        &self,
        task_id: &str,
        kind: NotificationKind,
    ) -> Result<Option<Notification>, crate::mailbox::MailboxError> {
        self.0.remove(task_id, kind)
    }
    fn snapshot(&self) -> Vec<Notification> {
        self.0.snapshot()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn load(&self, entries: Vec<Entry>) -> Result<(), crate::mailbox::MailboxError> {
        self.0.load(entries)
    }
}

#[test]
fn a_mailbox_that_ignores_ack_fails_the_named_check() {
    let failure = mailbox(&|| Arc::new(IgnoresAck::default()), None)
        .expect_err("the broken mailbox must fail");
    assert_eq!(failure.check, "mailbox.fifo", "{failure}");
}
