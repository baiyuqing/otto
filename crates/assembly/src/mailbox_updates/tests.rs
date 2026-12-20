//! Unit tests of the mailbox change signal.

use futures_util::FutureExt;
use otto_core::mailbox::{InMemoryMailbox, Notification};

use super::*;

fn notification(text: &str) -> Notification {
    Notification {
        text: text.into(),
        ..Notification::default()
    }
}

#[test]
fn each_mailbox_change_is_signalled_until_it_is_seen() {
    let mailbox = InMemoryMailbox::default();
    let mut updates = updates(&mailbox);
    assert!(!updates.has_changed().expect("mailbox alive"));
    assert_eq!(*updates.borrow(), 0);
    assert!(
        updates.changed().now_or_never().is_none(),
        "no change has happened yet"
    );

    mailbox.enqueue(notification("first")).unwrap();
    assert!(updates.has_changed().expect("mailbox alive"));
    assert!(matches!(updates.changed().now_or_never(), Some(Ok(()))));
    assert!(!updates.has_changed().expect("mailbox alive"));
    assert_eq!(*updates.borrow(), 1);
    assert!(updates.changed().now_or_never().is_none());

    mailbox.enqueue(notification("second")).unwrap();
    assert!(updates.has_changed().expect("mailbox alive"));
    assert_eq!(*updates.borrow_and_update(), 2);
    assert!(!updates.has_changed().expect("mailbox alive"));
}

#[test]
fn a_dropped_mailbox_closes_the_signal() {
    let mailbox = InMemoryMailbox::default();
    let mut updates = updates(&mailbox);
    drop(mailbox);

    assert!(updates.has_changed().is_err());
    assert!(matches!(updates.changed().now_or_never(), Some(Err(_))));
}
