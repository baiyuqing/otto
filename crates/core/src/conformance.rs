//! Behavioural contracts of the [`Mailbox`] port.
//!
//! The mailbox's FIFO, acknowledgement and deduplication rules are crash-safety
//! guarantees that every implementation, and every wrapper that forwards to
//! one, must keep. [`mailbox`] checks that against fresh instances; with a
//! `reopen` function it also checks that a durable implementation keeps them
//! across a restart. The `Session` port's checks are in
//! `otto_transcript::conformance`, which reports its failures as [`Failure`].
//!
//! Each failure names a stable check, such as `mailbox.fifo`, so a backend
//! author sees exactly which guarantee broke. The checks mutate only the
//! instances they are given. Fault injection (torn writes, lost `fsync`),
//! concurrency and performance stay with each backend's own tests.

use std::sync::Arc;

use crate::inbox::{Entry, Notification, NotificationKind};
use crate::mailbox::Mailbox;

/// One broken guarantee: the stable check name and what was observed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{check}: {detail}")]
pub struct Failure {
    pub check: &'static str,
    pub detail: String,
}

fn ensure(check: &'static str, condition: bool, detail: impl Into<String>) -> Result<(), Failure> {
    if condition {
        Ok(())
    } else {
        Err(Failure {
            check,
            detail: detail.into(),
        })
    }
}

fn fail<E: std::fmt::Display>(check: &'static str, step: &str) -> impl FnOnce(E) -> Failure {
    let step = step.to_owned();
    move |error| Failure {
        check,
        detail: format!("{step}: {error}"),
    }
}

/// Rebuilds a mailbox from the durable state of the one it is given.
pub type MailboxReopen<'a> = dyn Fn(Arc<dyn Mailbox>) -> Arc<dyn Mailbox> + 'a;

/// Runs every mailbox check against mailboxes from `fresh`. With `reopen`
/// (rebuild a mailbox from the same durable state) the `mailbox.reopen`
/// check also runs.
pub fn mailbox(
    fresh: &dyn Fn() -> Arc<dyn Mailbox>,
    reopen: Option<&MailboxReopen<'_>>,
) -> Result<(), Failure> {
    mailbox_fifo(fresh().as_ref())?;
    mailbox_dedup(fresh().as_ref())?;
    mailbox_batch(fresh().as_ref())?;
    mailbox_drain(fresh().as_ref())?;
    mailbox_remove(fresh().as_ref())?;
    mailbox_load(fresh().as_ref())?;
    if let Some(reopen) = reopen {
        mailbox_reopen(fresh(), reopen)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// mailbox checks
// ---------------------------------------------------------------------------

fn note(id: &str) -> Notification {
    Notification {
        text: format!("text {id}"),
        id: id.into(),
        ..Notification::default()
    }
}

fn ids(mailbox: &dyn Mailbox) -> Vec<String> {
    mailbox
        .queued()
        .into_iter()
        .map(|entry| entry.notification.id)
        .collect()
}

fn enqueue(
    check: &'static str,
    mailbox: &dyn Mailbox,
    notification: Notification,
) -> Result<u64, Failure> {
    mailbox
        .enqueue(notification)
        .map_err(fail(check, "enqueue"))
}

fn mailbox_fifo(mailbox: &dyn Mailbox) -> Result<(), Failure> {
    const CHECK: &str = "mailbox.fifo";
    for id in ["a", "b", "c"] {
        enqueue(CHECK, mailbox, note(id))?;
    }
    let snapshot = mailbox.queued();
    ensure(
        CHECK,
        ids(mailbox) == ["a", "b", "c"],
        format!("queued out of order: {:?}", ids(mailbox)),
    )?;
    mailbox.ack(snapshot[1].seq).map_err(fail(CHECK, "ack"))?;
    enqueue(CHECK, mailbox, note("d"))?;
    ensure(
        CHECK,
        ids(mailbox) == ["a", "c", "d"],
        format!(
            "ack or a later enqueue misplaced entries: {:?}",
            ids(mailbox)
        ),
    )?;
    ensure(
        CHECK,
        mailbox.len() == 3 && !mailbox.is_empty(),
        "len disagrees with queued",
    )
}

fn mailbox_dedup(mailbox: &dyn Mailbox) -> Result<(), Failure> {
    const CHECK: &str = "mailbox.dedup";
    let first = enqueue(CHECK, mailbox, note("a"))?;
    let again = enqueue(
        CHECK,
        mailbox,
        Notification {
            text: "retry".into(),
            ..note("a")
        },
    )?;
    ensure(
        CHECK,
        first == again && mailbox.len() == 1,
        "an id already queued was queued again",
    )
}

fn mailbox_batch(mailbox: &dyn Mailbox) -> Result<(), Failure> {
    const CHECK: &str = "mailbox.batch";
    enqueue(CHECK, mailbox, note("a"))?;
    mailbox
        .enqueue_batch(vec![note("b"), note("c")])
        .map_err(fail(CHECK, "enqueue_batch"))?;
    ensure(
        CHECK,
        ids(mailbox) == ["a", "b", "c"],
        format!("batch was not appended in order: {:?}", ids(mailbox)),
    )
}

fn mailbox_drain(mailbox: &dyn Mailbox) -> Result<(), Failure> {
    const CHECK: &str = "mailbox.drain";
    for id in ["a", "b", "c"] {
        enqueue(CHECK, mailbox, note(id))?;
    }
    let drained = mailbox.drain().map_err(fail(CHECK, "drain"))?;
    ensure(
        CHECK,
        drained
            .iter()
            .map(|notification| notification.id.as_str())
            .collect::<Vec<_>>()
            == ["a", "b", "c"]
            && mailbox.is_empty(),
        "drain did not atomically return the FIFO queue",
    )
}
fn mailbox_remove(mailbox: &dyn Mailbox) -> Result<(), Failure> {
    const CHECK: &str = "mailbox.remove";
    for (id, task) in [("a", "t1"), ("b", "t1"), ("c", "t2")] {
        enqueue(
            CHECK,
            mailbox,
            Notification {
                task_id: task.into(),
                kind: Some(NotificationKind::TaskFinished),
                ..note(id)
            },
        )?;
    }
    let removed = mailbox
        .remove("t1", NotificationKind::TaskFinished)
        .map_err(fail(CHECK, "remove"))?;
    ensure(
        CHECK,
        removed.map(|notification| notification.id) == Some("a".into())
            && ids(mailbox) == ["b", "c"],
        format!(
            "remove did not take only the first match: {:?}",
            ids(mailbox)
        ),
    )
}

fn mailbox_load(mailbox: &dyn Mailbox) -> Result<(), Failure> {
    const CHECK: &str = "mailbox.load";
    mailbox
        .load(vec![
            Entry {
                seq: 5,
                notification: note("a"),
            },
            Entry {
                seq: 9,
                notification: note("b"),
            },
        ])
        .map_err(fail(CHECK, "load"))?;
    ensure(
        CHECK,
        mailbox
            .queued()
            .iter()
            .map(|entry| entry.seq)
            .collect::<Vec<_>>()
            == [5, 9],
        "load did not restore the entries in order",
    )?;
    let next = enqueue(CHECK, mailbox, note("c"))?;
    ensure(
        CHECK,
        next > 9,
        format!("sequence numbering restarted at {next}"),
    )
}

fn mailbox_reopen(
    mailbox: Arc<dyn Mailbox>,
    reopen: &dyn Fn(Arc<dyn Mailbox>) -> Arc<dyn Mailbox>,
) -> Result<(), Failure> {
    const CHECK: &str = "mailbox.reopen";
    for id in ["a", "b", "c"] {
        enqueue(CHECK, mailbox.as_ref(), note(id))?;
    }
    let b = mailbox.queued()[1].seq;
    mailbox.ack(b).map_err(fail(CHECK, "ack"))?;
    let mailbox = reopen(mailbox);
    ensure(
        CHECK,
        ids(mailbox.as_ref()) == ["a", "c"],
        format!("pending entries changed: {:?}", ids(mailbox.as_ref())),
    )?;
    let again = enqueue(CHECK, mailbox.as_ref(), note("a"))?;
    ensure(
        CHECK,
        mailbox.len() == 2 && again == mailbox.queued()[0].seq,
        "a reopened mailbox queued a known id again",
    )
}

#[cfg(test)]
mod tests;
