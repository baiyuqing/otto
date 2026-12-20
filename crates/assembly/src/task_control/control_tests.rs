//! Unit tests of `TaskControl`, `Run` and `ControlRoute`: activity, the
//! authorization scope, the journals, follow-up accounting and the error text
//! of rejected guidance.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use otto_core::mailbox::InMemoryMailbox;

const INACTIVE_GUIDANCE: &str = "the active task has ended or is not accepting guidance";
const TASK_CHANGED: &str = "the active task changed before guidance was accepted";

fn journaled() -> (Arc<TaskControl>, Arc<InMemoryMailbox>) {
    let journal = Arc::new(InMemoryMailbox::default());
    let control = Arc::new(TaskControl::default());
    control.set_followup_journal(journal.clone());
    (control, journal)
}

fn journal_texts(journal: &InMemoryMailbox) -> Vec<String> {
    journal
        .queued()
        .into_iter()
        .map(|entry| entry.notification.text)
        .collect()
}

#[test]
fn is_active_is_true_only_while_the_run_of_a_logical_task_is_alive() {
    let control = Arc::new(TaskControl::default());
    assert!(!control.is_active());
    let run = control.begin("s1", "task").unwrap();
    assert!(control.is_active());
    drop(run);
    assert!(!control.is_active());
}

#[test]
fn the_authorization_scope_is_the_active_tasks_journal_scope() {
    let (control, journal) = journaled();
    assert_eq!(control.authorization_scope(), None);

    let run = control.begin("s1", "task").unwrap();
    let scope = control
        .authorization_scope()
        .expect("an active task has a scope");
    // `new_input_id`: `in_` followed by 32 hex digits.
    assert_eq!(scope.len(), 35, "{scope}");
    assert!(scope.starts_with("in_"), "{scope}");
    assert!(scope[3..].chars().all(|c| c.is_ascii_hexdigit()), "{scope}");

    control.queue_followup("first").unwrap();
    let entries = journal.queued();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].notification,
        Notification {
            kind: Some(NotificationKind::Message),
            text: "first".into(),
            id: format!("followup:{scope}:1"),
            scope: scope.clone(),
            ..Notification::default()
        }
    );
    assert_eq!(
        run.next_followup(),
        Some(Followup {
            text: "first".into(),
            input_id: format!("followup:{scope}:1"),
        })
    );

    // Process loss: the run never ends, and a resuming run adopts the scope
    // of the interrupted task.
    std::mem::forget(run);
    let restarted = Arc::new(TaskControl::default());
    restarted.set_followup_journal(journal.clone());
    let resumed = restarted.begin_resuming("s1", "", true).unwrap();
    assert_eq!(restarted.authorization_scope(), Some(scope));
    drop(resumed);
    assert_eq!(restarted.authorization_scope(), None);
}

#[test]
fn the_turn_queue_journal_is_the_first_one_installed() {
    let control = TaskControl::default();
    assert!(control.turn_queue_journal().is_none());

    let first = Arc::new(InMemoryMailbox::default());
    let second = Arc::new(InMemoryMailbox::default());
    control.set_turn_queue_journal(first.clone());
    control.set_turn_queue_journal(second.clone());

    let installed = control.turn_queue_journal().expect("installed journal");
    installed
        .enqueue(Notification {
            text: "turn".into(),
            ..Notification::default()
        })
        .unwrap();
    assert_eq!(journal_texts(&first), ["turn"]);
    assert!(second.is_empty(), "a later call is ignored");
}

#[test]
fn a_finished_followup_removes_only_its_own_journal_entry() {
    let (control, journal) = journaled();
    let run = control.begin("s1", "task").unwrap();
    control.queue_followup("first").unwrap();
    control.queue_followup("second").unwrap();

    let first = run.next_followup().unwrap();
    run.followup_done(&first);

    assert_eq!(journal_texts(&journal), ["second"]);
}

#[test]
fn a_requeued_followup_runs_next_again() {
    let control = Arc::new(TaskControl::default());
    let run = control.begin("s1", "task").unwrap();
    control.queue_followup("first").unwrap();
    control.queue_followup("second").unwrap();

    let first = run.next_followup().unwrap();
    run.requeue(first.clone());

    assert_eq!(run.next_followup(), Some(first));
    assert_eq!(
        run.next_followup().map(|followup| followup.text).as_deref(),
        Some("second")
    );
    assert_eq!(run.next_followup(), None);
}

#[test]
fn clearing_followups_counts_them_and_empties_queue_and_journal() {
    let (control, journal) = journaled();
    let run = control.begin("s1", "task").unwrap();
    control.queue_followup("first").unwrap();
    control.queue_followup("second").unwrap();

    assert_eq!(run.clear_followups(), 2);
    assert_eq!(run.next_followup(), None);
    assert!(journal.is_empty());
    assert_eq!(run.clear_followups(), 0);

    control.queue_followup("third").unwrap();
    assert_eq!(run.clear_followups(), 1);
}

#[test]
fn a_followup_that_could_not_be_saved_does_not_consume_a_sequence_number() {
    let journal = Arc::new(InMemoryMailbox::default());
    let failing = Arc::new(AtomicBool::new(true));
    let hook = Arc::clone(&failing);
    journal.set_persist(Box::new(move |_| {
        if hook.load(Ordering::SeqCst) {
            Err("disk full".into())
        } else {
            Ok(())
        }
    }));
    let control = Arc::new(TaskControl::default());
    control.set_followup_journal(journal.clone());
    let run = control.begin("s1", "task").unwrap();
    let scope = control.authorization_scope().unwrap();

    assert_eq!(
        control.queue_followup("lost"),
        Err(FOLLOWUP_NOT_PERSISTED.into())
    );
    failing.store(false, Ordering::SeqCst);
    for index in 1..=MAX_FOLLOWUPS {
        control
            .queue_followup(&format!("kept {index}"))
            .unwrap_or_else(|error| panic!("follow-up {index}: {error}"));
    }
    assert_eq!(
        control.queue_followup("overflow"),
        Err(format!(
            "the active task reached its {MAX_FOLLOWUPS} follow-up limit"
        ))
    );

    assert_eq!(
        run.next_followup(),
        Some(Followup {
            text: "kept 1".into(),
            input_id: format!("followup:{scope}:1"),
        })
    );
    assert_eq!(journal.len(), MAX_FOLLOWUPS);
}

#[test]
fn text_of_exactly_the_byte_limit_is_accepted_after_trimming() {
    let limit = "x".repeat(MAX_TEXT_BYTES);
    assert_eq!(checked_text(&limit), Ok(limit.as_str()));
    assert_eq!(checked_text(&format!("  {limit}\n")), Ok(limit.as_str()));
    assert_eq!(
        checked_text(&format!("{limit}x")),
        Err(format!("text must be at most {MAX_TEXT_BYTES} UTF-8 bytes"))
    );
}

#[test]
fn guidance_needs_an_active_task_of_the_same_session() {
    let control = Arc::new(TaskControl::default());
    assert_eq!(
        control.steer_with_provenance("s1", 1, "guidance", None, None),
        Err(TASK_CHANGED.into())
    );

    let run = control.begin("s1", "task").unwrap();
    assert_eq!(
        control.steer_with_provenance("s2", 1, "guidance", None, None),
        Err(TASK_CHANGED.into())
    );
    // The session matches; the steering of the runner has no active run, so
    // the rejection comes from steering.
    assert_eq!(
        control.steer_with_provenance("s1", 1, "guidance", None, None),
        Err(INACTIVE_GUIDANCE.into())
    );
    drop(run);
    assert_eq!(
        control.steer_with_provenance("s1", 1, "guidance", None, None),
        Err(TASK_CHANGED.into())
    );
}

#[test]
fn rejected_guidance_reports_the_reason_of_steering() {
    let control = Arc::new(TaskControl::default());
    let _run = control.begin("s1", "task").unwrap();
    assert_eq!(
        control.steer_with_provenance("s1", 1, " \n ", None, None),
        Err("guidance must contain non-whitespace characters".into())
    );
    assert_eq!(
        control.steer_with_provenance("s1", 1, &"x".repeat(MAX_TEXT_BYTES + 1), None, None),
        Err(format!(
            "guidance must be at most {MAX_TEXT_BYTES} UTF-8 bytes"
        ))
    );
}

#[test]
fn a_failed_steer_is_recorded_and_ends_the_routing_choice() {
    let control = Arc::new(TaskControl::default());
    let _run = control.begin("s1", "task").unwrap();
    let route = ControlRoute::new(Some("request-1".into()), None);

    assert_eq!(
        route.steer(&control, "s1", 1, "guidance"),
        Err(INACTIVE_GUIDANCE.into())
    );
    assert_eq!(route.route(), Some(Route::Failed(INACTIVE_GUIDANCE.into())));
    assert_eq!(route.steer(&control, "s1", 1, "guidance"), Ok(false));
    assert!(!route.queue());
    assert!(!route.reply());
    assert_eq!(route.route(), Some(Route::Failed(INACTIVE_GUIDANCE.into())));
}

#[test]
fn a_reply_is_the_first_and_only_routing_choice() {
    let control = Arc::new(TaskControl::default());
    let _run = control.begin("s1", "task").unwrap();
    let route = ControlRoute::default();
    assert_eq!(route.route(), None);

    assert!(route.reply());
    assert_eq!(route.route(), Some(Route::Replied));
    assert!(!route.reply());
    assert!(!route.queue());
    assert_eq!(route.steer(&control, "s1", 1, "guidance"), Ok(false));
    assert_eq!(route.route(), Some(Route::Replied));
}
