use super::*;

#[test]
fn validates_bounds_and_assigns_visible_ids() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    let ticket = steering.ticket().expect("active ticket");
    assert_eq!(steering.submit_for(ticket, "  \n"), Err(SubmitError::Empty));
    assert_eq!(
        steering.submit_for(ticket, &"x".repeat(MAX_BYTES + 1)),
        Err(SubmitError::TooLong)
    );
    let first = steering.submit_for(ticket, "ok").expect("within capacity");
    assert_eq!(first.id, 1);
    assert_eq!(first.status, Status::Queued);
    for _ in 1..MAX_MESSAGES {
        steering.submit_for(ticket, "ok").expect("within capacity");
    }
    assert_eq!(steering.submit_for(ticket, "full"), Err(SubmitError::Full));
    assert_eq!(run.drain().len(), MAX_MESSAGES);
    assert!(
        steering
            .messages()
            .iter()
            .all(|message| message.status == Status::Delivered)
    );
}

#[test]
fn withdraw_only_removes_undelivered_message() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    let ticket = steering.ticket().unwrap();
    let message = steering.submit_for(ticket, "withdraw me").unwrap();
    assert_eq!(
        steering.withdraw(message.id).unwrap().unwrap().status,
        Status::Withdrawn
    );
    assert!(run.drain().is_empty());
    assert_eq!(steering.messages()[0].text, "withdraw me");
    assert_eq!(steering.messages()[0].status, Status::Withdrawn);
    assert!(steering.withdraw(message.id).unwrap().is_none());
}

#[test]
fn completion_discards_undelivered_messages() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    let ticket = steering.ticket().unwrap();
    let message = steering.submit_for(ticket, "drop me").unwrap();
    drop(run);
    assert_eq!(steering.ticket(), None);
    assert_eq!(
        steering.messages(),
        vec![Message {
            id: message.id,
            text: "drop me".into(),
            status: Status::Discarded,
            input_id: String::new(),
            input_provenance: None,
        }]
    );
}

#[test]
fn a_run_end_hands_its_undelivered_guidance_to_the_frontend_once() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    steering.submit_for(ticket, "delivered").unwrap();
    assert_eq!(run.drain().len(), 1);
    let dropped = steering.submit_for(ticket, "dropped").unwrap();
    assert!(
        steering.take_discarded().is_empty(),
        "an active run has lost nothing"
    );
    drop(run);
    let reported = steering.take_discarded();
    assert_eq!(reported.len(), 1);
    assert_eq!(reported[0].id, dropped.id);
    assert_eq!(reported[0].text, "dropped");
    assert_eq!(reported[0].status, Status::Discarded);
    assert!(
        steering.take_discarded().is_empty(),
        "a loss is reported exactly once"
    );
}

#[test]
fn a_withdrawn_message_is_never_reported_as_a_loss() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    let withdrawn = steering.submit_for(ticket, "withdraw me").unwrap();
    steering.withdraw(withdrawn.id).unwrap().unwrap();
    drop(run);
    assert!(steering.take_discarded().is_empty());
}

#[test]
fn ticket_cannot_target_a_later_run_and_close_is_atomic() {
    let steering = Arc::new(Steering::default());
    let first = steering.begin();
    let old_ticket = steering.ticket().expect("first ticket");
    assert_eq!(first.take_or_close(), None);
    assert_eq!(
        steering.submit_for(old_ticket, "late"),
        Err(SubmitError::Inactive)
    );
    drop(first);

    let second = steering.begin();
    let new_ticket = steering.ticket().expect("second ticket");
    assert_ne!(old_ticket, new_ticket);
    assert_eq!(
        steering.submit_for(old_ticket, "stale"),
        Err(SubmitError::Inactive)
    );
    steering.submit_for(new_ticket, "current").unwrap();
    assert_eq!(second.take_or_close().unwrap()[0].text, "current");
    assert_eq!(second.take_or_close(), None);
    assert_eq!(steering.ticket(), None);
}

fn journaled() -> (Arc<Steering>, Arc<otto_core::inbox::Inbox>) {
    let journal = Arc::new(otto_core::inbox::Inbox::default());
    let steering = Arc::new(Steering::default());
    steering.set_journal(journal.clone());
    (steering, journal)
}

#[test]
fn journaled_guidance_is_scoped_to_its_turn_and_removed_when_delivered() {
    let (steering, journal) = journaled();
    let run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    let message = steering.submit_for(ticket, "look at b.rs").unwrap();
    assert_eq!(message.input_id, "steer:op_t1:1");
    let queued = journal.queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].notification.scope, "op_t1");
    assert_eq!(queued[0].notification.id, "steer:op_t1:1");
    for delivered in run.drain() {
        steering.delivered(&delivered);
    }
    assert!(journal.is_empty());
}

#[test]
fn every_run_end_discards_journaled_guidance() {
    let (steering, journal) = journaled();
    let run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    steering.submit_for(ticket, "late").unwrap();
    let withdrawn = steering.submit_for(ticket, "withdraw me").unwrap();
    steering.withdraw(withdrawn.id).unwrap().unwrap();
    assert_eq!(journal.len(), 1);
    drop(run);
    assert!(journal.is_empty());
}

#[test]
fn process_loss_hands_guidance_to_the_resuming_turn_only() {
    let (steering, journal) = journaled();
    let run = steering.begin_turn("op_lost", None);
    let ticket = steering.ticket().unwrap();
    steering.submit_for(ticket, "use the new API").unwrap();
    // Process loss: the run is never dropped.
    std::mem::forget(run);
    journal.push(Notification {
        text: "stale".into(),
        id: "steer:op_older:1".into(),
        scope: "op_older".into(),
        ..Notification::default()
    });

    // The next process: a fresh registry over the same journal.
    let restarted = Arc::new(Steering::default());
    restarted.set_journal(journal.clone());
    let run = restarted.begin_turn("op_resume", Some("op_lost"));
    let restored = run.drain();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].text, "use the new API");
    assert_eq!(restored[0].input_id, "steer:op_lost:1");
    assert_eq!(
        journal.len(),
        1,
        "the stale entry is gone and the restored one stays until delivery"
    );
    restarted.delivered(&restored[0]);
    assert!(journal.is_empty());
}

#[test]
fn a_turn_that_resumes_nothing_discards_every_other_turns_guidance() {
    let (steering, journal) = journaled();
    journal.push(Notification {
        text: "old".into(),
        id: "steer:op_old:1".into(),
        scope: "op_old".into(),
        ..Notification::default()
    });
    let run = steering.begin_turn("op_new", None);
    assert!(run.drain().is_empty());
    assert!(journal.is_empty());
}

#[test]
fn guidance_that_cannot_be_saved_is_not_accepted() {
    let journal = Arc::new(otto_core::inbox::Inbox::default());
    journal.set_persist(Box::new(|_| Err("disk full".into())));
    let steering = Arc::new(Steering::default());
    steering.set_journal(journal.clone());
    let run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    assert_eq!(
        steering.submit_for(ticket, "hello"),
        Err(SubmitError::NotPersisted)
    );
    assert!(run.drain().is_empty());
    assert!(journal.is_empty());
}

#[test]
fn guidance_with_unknown_commit_status_remains_queued_and_is_reported() {
    let journal = Arc::new(otto_core::inbox::Inbox::default());
    journal.set_persist(Box::new(|_| {
        Err(otto_core::mailbox::PersistError::unknown("directory sync"))
    }));
    let steering = Arc::new(Steering::default());
    steering.set_journal(journal.clone());
    let run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();

    assert_eq!(
        steering.submit_input(ticket, "hello", Some("req-1")),
        Err(SubmitError::CommitUnknown)
    );
    assert_eq!(run.drain().len(), 1);
    assert_eq!(journal.len(), 1);
}

#[test]
fn a_withdrawal_persistence_failure_keeps_guidance_queued() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let persisted = Arc::clone(&calls);
    let journal = Arc::new(otto_core::inbox::Inbox::default());
    journal.set_persist(Box::new(move |_| {
        if persisted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            Ok(())
        } else {
            Err(otto_core::mailbox::PersistError::before("disk full"))
        }
    }));
    let steering = Arc::new(Steering::default());
    steering.set_journal(journal.clone());
    let _run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    let message = steering.submit_for(ticket, "keep me").unwrap();

    let error = steering
        .withdraw(message.id)
        .expect_err("withdrawal must fail");

    assert!(error.definitely_not_committed(), "{error}");
    assert_eq!(steering.messages()[0].status, Status::Queued);
    assert_eq!(journal.len(), 1);
}

#[test]
fn a_repeated_request_id_returns_the_first_message() {
    let steering = Arc::new(Steering::default());
    let _run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    let first = steering
        .submit_input(ticket, "hello", Some("req-1"))
        .unwrap();
    let again = steering
        .submit_input(ticket, "hello", Some("req-1"))
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(first.input_id, "req-1");
    assert_eq!(steering.messages().len(), 1);
}

#[test]
fn interrupt_step_needs_an_active_run_and_queued_guidance() {
    let steering = Arc::new(Steering::default());
    assert_eq!(steering.interrupt_step(), Err(InterruptError::Inactive));
    let run = steering.begin();
    let token = CancellationToken::new();
    run.arm(&token);
    // Without queued guidance nothing is cancelled and nothing is pending.
    assert_eq!(steering.interrupt_step(), Err(InterruptError::NoGuidance));
    assert!(!token.is_cancelled());
    let later = CancellationToken::new();
    run.arm(&later);
    assert!(!later.is_cancelled());

    steering.submit("one").expect("accepted");
    steering.submit("two").expect("accepted");
    assert_eq!(steering.interrupt_step(), Ok(2));
    assert!(later.is_cancelled(), "the registered token is cancelled");
    drop(run);
    assert_eq!(steering.interrupt_step(), Err(InterruptError::Inactive));
}

#[test]
fn an_interrupt_without_a_registered_step_cancels_the_next_armed_token() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    steering.submit("go").expect("accepted");
    let first = CancellationToken::new();
    run.arm(&first);
    run.disarm();
    assert_eq!(steering.interrupt_step(), Ok(1));
    assert!(!first.is_cancelled(), "a disarmed token is not cancelled");
    let next = CancellationToken::new();
    run.arm(&next);
    assert!(next.is_cancelled());
    // The request stays pending until delivery, so a second arm is cut too.
    run.disarm();
    let after = CancellationToken::new();
    run.arm(&after);
    assert!(after.is_cancelled());
}

#[test]
fn delivery_clears_a_pending_interrupt() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    steering.submit("go").expect("accepted");
    steering.interrupt_step().expect("accepted");
    assert_eq!(run.drain().len(), 1);
    let token = CancellationToken::new();
    run.arm(&token);
    assert!(!token.is_cancelled());

    run.disarm();
    steering.submit("again").expect("accepted");
    steering.interrupt_step().expect("accepted");
    assert!(run.take_or_close().is_some());
    let token = CancellationToken::new();
    run.arm(&token);
    assert!(!token.is_cancelled());
}

#[test]
fn withdrawing_the_last_message_clears_a_pending_interrupt() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    let first = steering.submit("one").expect("accepted");
    let second = steering.submit("two").expect("accepted");
    steering.interrupt_step().expect("accepted");
    steering
        .withdraw(first.id)
        .expect("persist withdrawal")
        .expect("withdrawn");
    let token = CancellationToken::new();
    run.arm(&token);
    assert!(token.is_cancelled(), "guidance is still queued");

    run.disarm();
    steering
        .withdraw(second.id)
        .expect("persist withdrawal")
        .expect("withdrawn");
    let token = CancellationToken::new();
    run.arm(&token);
    assert!(!token.is_cancelled(), "nothing is left to deliver");
    // A message accepted later is not covered by the cleared request.
    steering.submit("three").expect("accepted");
    let token = CancellationToken::new();
    run.arm(&token);
    assert!(!token.is_cancelled());
}

#[test]
fn guidance_of_exactly_the_byte_limit_is_accepted() {
    let steering = Arc::new(Steering::default());
    let _run = steering.begin();
    let ticket = steering.ticket().unwrap();
    let text = "x".repeat(MAX_BYTES);
    let message = steering.submit_for(ticket, &text).expect("at the limit");
    assert_eq!(message.text, text);
}

#[test]
fn journaled_guidance_is_a_user_message_notification() {
    let (steering, journal) = journaled();
    let _run = steering.begin_turn("op_t1", None);
    let ticket = steering.ticket().unwrap();
    steering.submit_for(ticket, "look at b.rs").unwrap();
    let queued = journal.queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(
        queued[0].notification,
        Notification {
            kind: Some(NotificationKind::UserMessage),
            text: "look at b.rs".into(),
            id: "steer:op_t1:1".into(),
            scope: "op_t1".into(),
            ..Notification::default()
        }
    );
}

#[test]
fn run_history_keeps_the_newest_max_history_messages() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    let ticket = steering.ticket().unwrap();
    let total = MAX_HISTORY + 1;
    let mut submitted = 0;
    while submitted < total {
        let batch = (total - submitted).min(MAX_MESSAGES);
        for _ in 0..batch {
            steering.submit_for(ticket, "note").unwrap();
        }
        assert_eq!(run.drain().len(), batch);
        submitted += batch;
    }
    let ids: Vec<u64> = steering.messages().iter().map(|m| m.id).collect();
    let expected: Vec<u64> = (2..=u64::try_from(total).unwrap()).collect();
    assert_eq!(ids, expected);
}

#[test]
fn a_superseded_run_does_not_touch_the_active_run() {
    let steering = Arc::new(Steering::default());
    let first = steering.begin();
    let second = steering.begin();
    let ticket = steering.ticket().unwrap();
    let current = steering.submit_for(ticket, "current").unwrap();
    assert_eq!(steering.interrupt_step(), Ok(1));

    let stale_token = CancellationToken::new();
    first.arm(&stale_token);
    assert!(!stale_token.is_cancelled(), "a stale run registers no step");
    assert!(first.drain().is_empty());
    assert_eq!(first.take_or_close(), None);
    drop(first);

    assert_eq!(steering.ticket(), Some(ticket));
    assert_eq!(steering.messages(), vec![current.clone()]);
    assert!(steering.take_discarded().is_empty());
    let token = CancellationToken::new();
    second.arm(&token);
    assert!(token.is_cancelled(), "the pending interrupt still applies");
    assert_eq!(second.take_or_close(), Some(vec![current]));
}

#[test]
fn discarded_guidance_keeps_the_newest_max_discarded_messages() {
    let steering = Arc::new(Steering::default());
    let run = steering.begin();
    let ticket = steering.ticket().unwrap();
    for _ in 0..MAX_MESSAGES {
        steering.submit_for(ticket, "lost").unwrap();
    }
    drop(run);
    assert_eq!(steering.take_discarded().len(), MAX_DISCARDED);

    let run = steering.begin();
    let ticket = steering.ticket().unwrap();
    for _ in 0..MAX_MESSAGES {
        steering.submit_for(ticket, "lost").unwrap();
    }
    drop(run);
    let run = steering.begin();
    let ticket = steering.ticket().unwrap();
    let last = steering.submit_for(ticket, "last").unwrap();
    drop(run);
    let discarded = steering.take_discarded();
    assert_eq!(discarded.len(), MAX_DISCARDED);
    assert_eq!(discarded.last().unwrap().id, last.id);
    assert_eq!(
        discarded[0].id,
        last.id - u64::try_from(MAX_DISCARDED - 1).unwrap()
    );
}
