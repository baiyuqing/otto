use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

fn notification(task_id: &str, kind: NotificationKind) -> Notification {
    Notification {
        task_id: task_id.into(),
        kind: Some(kind),
        text: format!("{task_id} {}", kind.as_str()),
        usage: None,
        ..Default::default()
    }
}

#[test]
fn drain_returns_items_in_push_order_and_empties_the_queue() {
    let inbox = Inbox::new(None);
    inbox.push(notification("t1", NotificationKind::TaskReport));
    inbox.push(notification("t2", NotificationKind::TaskFinished));
    assert_eq!(inbox.len(), 2);

    let drained = inbox.drain().expect("drain");
    assert_eq!(
        drained
            .iter()
            .map(|item| item.task_id.as_str())
            .collect::<Vec<_>>(),
        ["t1", "t2"]
    );
    assert!(inbox.is_empty());
    assert!(inbox.drain().expect("drain").is_empty());
}

#[test]
fn snapshot_copies_without_draining() {
    let inbox = Inbox::new(None);
    inbox.push(notification("t1", NotificationKind::Message));
    let copied = inbox.snapshot();
    assert_eq!(copied.len(), 1);
    assert_eq!(copied[0].task_id, "t1");
    assert_eq!(inbox.len(), 1);
}

#[test]
fn remove_takes_the_first_match_and_leaves_the_rest() {
    let inbox = Inbox::new(None);
    inbox.push(notification("t1", NotificationKind::TaskReport));
    inbox.push(notification("t1", NotificationKind::TaskFinished));
    inbox.push(notification("t1", NotificationKind::TaskReport));

    let removed = inbox
        .remove("t1", NotificationKind::TaskReport)
        .expect("persist removal")
        .expect("a report was queued");
    assert_eq!(removed.text, "t1 task_report");
    assert_eq!(inbox.len(), 2);
    assert!(
        inbox
            .remove("t2", NotificationKind::TaskReport)
            .expect("remove miss")
            .is_none()
    );
    assert_eq!(inbox.len(), 2);
}

#[test]
fn the_change_callback_runs_for_every_mutation_that_moved_an_item() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let inbox = Inbox::new(Some(Box::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    })));

    inbox.push(notification("t1", NotificationKind::Message));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    assert!(
        inbox
            .remove("t2", NotificationKind::Message)
            .expect("remove miss")
            .is_none()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "a miss must not notify");

    assert!(
        inbox
            .remove("t1", NotificationKind::Message)
            .expect("remove")
            .is_some()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    assert!(inbox.drain().expect("empty drain").is_empty());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "an empty drain must not notify"
    );

    inbox.push(notification("t3", NotificationKind::TaskFinished));
    assert_eq!(inbox.drain().expect("drain").len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[test]
fn the_context_type_separates_parent_messages_from_task_notifications() {
    assert_eq!(
        notification("t1", NotificationKind::Message).context_type(),
        "parent_message"
    );
    assert_eq!(
        notification("t1", NotificationKind::TaskReport).context_type(),
        "task_notification"
    );
    assert_eq!(
        notification("t1", NotificationKind::TaskFinished).context_type(),
        "task_notification"
    );
    assert_eq!(
        Notification::default().context_type(),
        "task_notification",
        "an unset kind is not a parent message"
    );
}

#[test]
fn kind_strings_match_the_persisted_names() {
    assert_eq!(NotificationKind::TaskFinished.as_str(), "task_finished");
    assert_eq!(NotificationKind::TaskReport.as_str(), "task_report");
    assert_eq!(NotificationKind::Message.as_str(), "message");
    assert_eq!(NotificationKind::UserMessage.as_str(), "user_message");
}

#[test]
fn sequence_numbers_are_unique_and_increase_with_every_push() {
    let inbox = Inbox::new(None);
    inbox.push(notification("t1", NotificationKind::Message));
    inbox.push(notification("t2", NotificationKind::Message));
    let queued = inbox.queued();
    assert_eq!(queued.len(), 2);
    assert!(queued[0].seq < queued[1].seq);
}

#[test]
fn load_continues_numbering_after_the_highest_loaded_sequence() {
    let inbox = Inbox::new(None);
    inbox
        .load(vec![
            Entry {
                seq: 5,
                notification: notification("t1", NotificationKind::Message),
            },
            Entry {
                seq: 9,
                notification: notification("t2", NotificationKind::Message),
            },
        ])
        .expect("load");
    assert_eq!(inbox.len(), 2);
    inbox.push(notification("t3", NotificationKind::Message));
    let queued = inbox.queued();
    assert_eq!(queued[2].seq, 10);
}

#[test]
fn load_with_entries_signals_a_change_but_never_persists() {
    let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&changes);
    let inbox = Inbox::new(Some(Box::new(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    })));
    let persists = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let recorder = Arc::clone(&persists);
    inbox.set_persist(Box::new(move |_entries| {
        recorder.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }));

    inbox
        .load(vec![
            Entry {
                seq: 0,
                notification: notification("t1", NotificationKind::Message),
            },
            Entry {
                seq: 1,
                notification: notification("t2", NotificationKind::Message),
            },
        ])
        .expect("load");

    assert_eq!(
        changes.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a load that seeds entries runs the change callback exactly once"
    );
    assert_eq!(
        persists.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "load restores what is already on disk, so it must not persist"
    );
}

#[test]
fn load_with_no_entries_signals_nothing() {
    let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&changes);
    let inbox = Inbox::new(Some(Box::new(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    })));
    let persists = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let recorder = Arc::clone(&persists);
    inbox.set_persist(Box::new(move |_entries| {
        recorder.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }));

    inbox.load(Vec::new()).expect("load empty");

    assert_eq!(
        changes.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "an empty load has nothing to wake a turn for"
    );
    assert_eq!(persists.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn remove_seq_takes_only_the_matching_entry_and_a_concurrent_push_stays_queued() {
    let inbox = Inbox::new(None);
    inbox.push(notification("t1", NotificationKind::Message));
    inbox.push(notification("t2", NotificationKind::Message));
    let queued = inbox.queued();
    assert_eq!(queued.len(), 2);

    // A push that lands between reading the queue and removing its first
    // entry (simulating a push racing a delivery loop) must not be lost
    // or reordered.
    inbox.push(notification("t3", NotificationKind::Message));

    let removed = inbox
        .remove_seq(queued[0].seq)
        .expect("persist removal")
        .expect("first entry");
    assert_eq!(removed.task_id, "t1");

    let remaining = inbox.queued();
    assert_eq!(
        remaining
            .iter()
            .map(|entry| entry.notification.task_id.as_str())
            .collect::<Vec<_>>(),
        ["t2", "t3"]
    );

    assert!(
        inbox
            .remove_seq(queued[0].seq)
            .expect("remove miss")
            .is_none(),
        "already removed"
    );
}

#[test]
fn the_persist_hook_sees_the_full_list_after_every_mutation() {
    let seen: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&seen);
    let inbox = Inbox::new(None);
    inbox.set_persist(Box::new(move |entries| {
        recorder.lock().unwrap().push(
            entries
                .iter()
                .map(|entry| entry.notification.task_id.clone())
                .collect(),
        );
        Ok(())
    }));

    inbox.push(notification("t1", NotificationKind::Message));
    inbox.push(notification("t2", NotificationKind::Message));
    let seq = inbox.queued()[0].seq;
    inbox.remove_seq(seq).expect("remove");

    let calls = seen.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            vec!["t1".to_string()],
            vec!["t1".to_string(), "t2".to_string()],
            vec!["t2".to_string()],
        ]
    );
}

#[test]
fn a_precommit_enqueue_failure_is_never_visible_or_signaled() {
    let changes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&changes);
    let inbox = Inbox::new(Some(Box::new(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    })));
    inbox.set_persist(Box::new(|_| Err(PersistError::before("disk full"))));

    let error = inbox
        .enqueue(notification("t1", NotificationKind::Message))
        .expect_err("enqueue must fail");

    assert!(error.definitely_not_committed(), "{error}");
    assert!(inbox.is_empty());
    assert_eq!(changes.load(Ordering::SeqCst), 0);
}

#[test]
fn a_commit_unknown_enqueue_remains_visible_and_signals() {
    let changes = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&changes);
    let inbox = Inbox::new(Some(Box::new(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    })));
    inbox.set_persist(Box::new(|_| Err(PersistError::unknown("directory sync"))));

    let error = inbox
        .enqueue(notification("t1", NotificationKind::Message))
        .expect_err("commit is uncertain");

    assert!(error.commit_unknown(), "{error}");
    assert_eq!(inbox.len(), 1);
    assert_eq!(changes.load(Ordering::SeqCst), 1);
}

#[test]
fn a_precommit_batch_failure_exposes_none_of_the_batch() {
    let inbox = Inbox::new(None);
    inbox.set_persist(Box::new(|_| Err(PersistError::before("disk full"))));

    let error = inbox
        .enqueue_batch(vec![
            notification("t1", NotificationKind::Message),
            notification("t2", NotificationKind::Message),
        ])
        .expect_err("batch must fail");

    assert!(error.definitely_not_committed(), "{error}");
    assert!(inbox.is_empty());
}

#[test]
fn a_commit_unknown_batch_retains_the_complete_batch() {
    let inbox = Inbox::new(None);
    inbox.set_persist(Box::new(|_| Err(PersistError::unknown("directory sync"))));

    let error = inbox
        .enqueue_batch(vec![
            notification("t1", NotificationKind::Message),
            notification("t2", NotificationKind::Message),
        ])
        .expect_err("batch commit must be uncertain");

    assert!(error.commit_unknown(), "{error}");
    assert_eq!(inbox.len(), 2);
}

#[test]
fn a_failed_ack_retains_the_entry_without_signaling_a_change() {
    let calls = Arc::new(AtomicUsize::new(0));
    let persisted = Arc::clone(&calls);
    let inbox = Inbox::new(None);
    inbox.set_persist(Box::new(move |_| {
        if persisted.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(())
        } else {
            Err(PersistError::before("disk full"))
        }
    }));
    let seq = inbox
        .enqueue(notification("t1", NotificationKind::Message))
        .expect("enqueue");

    let error = inbox.remove_seq(seq).expect_err("ack must fail");

    assert!(error.definitely_not_committed(), "{error}");
    assert_eq!(inbox.queued()[0].seq, seq);
}

#[test]
fn a_failed_drain_retains_the_complete_queue() {
    let calls = Arc::new(AtomicUsize::new(0));
    let persisted = Arc::clone(&calls);
    let inbox = Inbox::new(None);
    inbox.set_persist(Box::new(move |_| {
        if persisted.fetch_add(1, Ordering::SeqCst) < 2 {
            Ok(())
        } else {
            Err(PersistError::before("disk full"))
        }
    }));
    inbox
        .enqueue(notification("t1", NotificationKind::Message))
        .expect("first enqueue");
    inbox
        .enqueue(notification("t2", NotificationKind::Message))
        .expect("second enqueue");

    let error = inbox.drain().expect_err("drain must fail");

    assert!(error.definitely_not_committed(), "{error}");
    assert_eq!(inbox.len(), 2);
}

#[test]
fn load_rejects_duplicate_ids_out_of_order_and_exhausted_sequences() {
    let inbox = Inbox::new(None);
    let duplicate = vec![
        Entry {
            seq: 1,
            notification: Notification {
                id: "same".into(),
                ..notification("t1", NotificationKind::Message)
            },
        },
        Entry {
            seq: 2,
            notification: Notification {
                id: "same".into(),
                ..notification("t2", NotificationKind::Message)
            },
        },
    ];
    assert!(matches!(
        inbox.load(duplicate),
        Err(MailboxError::InvalidSnapshot { .. })
    ));
    assert!(matches!(
        inbox.load(vec![
            Entry {
                seq: 2,
                notification: notification("t1", NotificationKind::Message),
            },
            Entry {
                seq: 1,
                notification: notification("t2", NotificationKind::Message),
            },
        ]),
        Err(MailboxError::InvalidSnapshot { .. })
    ));
    assert!(matches!(
        inbox.load(vec![Entry {
            seq: u64::MAX,
            notification: notification("t1", NotificationKind::Message),
        }]),
        Err(MailboxError::SequenceExhausted)
    ));
    assert!(inbox.is_empty());
}

#[test]
fn enqueue_rejects_an_oversized_entry_without_making_it_visible() {
    let inbox = Inbox::new(None);
    let error = inbox
        .enqueue(Notification {
            text: "x".repeat(MAX_MAILBOX_ENTRY_BYTES + 1),
            ..Notification::default()
        })
        .expect_err("oversized entry");
    assert!(matches!(error, MailboxError::Capacity { .. }));
    assert!(inbox.is_empty());
}

#[test]
fn dropping_a_subscription_unregisters_its_listener() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let inbox = Inbox::new(None);
    let subscription = inbox.on_change(Box::new(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(inbox.listener_count(), 1);
    drop(subscription);
    assert_eq!(inbox.listener_count(), 0);

    inbox.push(notification("t1", NotificationKind::Message));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_second_persist_hook_is_ignored() {
    let first_calls = Arc::new(AtomicUsize::new(0));
    let second_calls = Arc::new(AtomicUsize::new(0));
    let inbox = Inbox::new(None);
    let first = Arc::clone(&first_calls);
    inbox.set_persist(Box::new(move |_| {
        first.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let second = Arc::clone(&second_calls);
    inbox.set_persist(Box::new(move |_| {
        second.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));

    inbox.push(notification("t1", NotificationKind::Message));

    assert_eq!(first_calls.load(Ordering::SeqCst), 1);
    assert_eq!(second_calls.load(Ordering::SeqCst), 0);
}
