//! The turn budget seen by a scripted runner: the exhausted root a test can
//! start and the one `turn_budget_wake_skipped` record written for it.

use super::*;
use otto_core::budget::{BudgetKind, Exceeded};
use otto_core::inbox::Notification;
use otto_turn_limits::budget::{BudgetPolicy, SkipReport, WakeGate, Withheld};
use std::num::NonZeroU64;

fn runner_with(tasks: &Arc<Tasks>, diagnostics: &Arc<RecordingDiagnostics>) -> Runner {
    Runner::scripted_with_budget(
        SharedSession::memory(Header::default()),
        answering("unused") as Arc<dyn Provider + Send + Sync>,
        Arc::clone(tasks),
        Vec::new(),
        BudgetPolicy::default(),
        Some(Arc::clone(diagnostics) as Arc<dyn Diagnostics>),
    )
}

fn notification(task: &str) -> Notification {
    Notification {
        task_id: task.into(),
        text: format!("{task} finished"),
        ..Notification::default()
    }
}

fn one_token_used() -> Exceeded {
    Exceeded {
        kind: BudgetKind::Tokens,
        limit: NonZeroU64::new(1).unwrap(),
        used: 1,
    }
}

#[test]
fn an_exhausted_root_withholds_wake_turns_and_refuses_follow_ups() {
    let tasks = Arc::new(Tasks::new());
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with(&tasks, &diagnostics);
    runner.exhaust_root_budget();

    let refused = runner.followup_budget().err();
    assert_eq!(refused, Some(one_token_used()));
    let WakeGate::Withheld(withheld) = runner.wake_gate() else {
        panic!("an exhausted root withholds the wake turn");
    };
    assert_eq!(
        withheld,
        Withheld {
            budget_id: "exhausted-for-tests".into(),
            exceeded: one_token_used(),
            report: SkipReport::Due,
        }
    );
}

#[test]
fn a_root_with_no_usage_admits_a_wake_turn() {
    let tasks = Arc::new(Tasks::new());
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with(&tasks, &diagnostics);
    assert!(matches!(runner.wake_gate(), WakeGate::Admit(_)));
    assert!(runner.followup_budget().is_ok());
}

/// The first withheld wake of a root writes one record with the number of
/// queued notifications and returns that number. Later withheld wakes of the
/// same root write nothing.
#[test]
fn a_withheld_wake_is_reported_once_per_root_with_the_queued_count() {
    let tasks = Arc::new(Tasks::new());
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with(&tasks, &diagnostics);
    tasks.notifications().push(notification("t1"));
    tasks.notifications().push(notification("t2"));
    runner.exhaust_root_budget();

    let WakeGate::Withheld(first) = runner.wake_gate() else {
        panic!("an exhausted root withholds the wake turn");
    };
    assert_eq!(first.report, SkipReport::Due);
    assert_eq!(runner.report_wake_withheld(&first), Some(2));
    assert_eq!(
        diagnostics.wake_skips(),
        vec![("exhausted-for-tests".to_string(), 2)]
    );

    let WakeGate::Withheld(second) = runner.wake_gate() else {
        panic!("the root stays exhausted");
    };
    assert_eq!(second.report, SkipReport::Written);
    assert_eq!(runner.report_wake_withheld(&second), None);
    assert_eq!(diagnostics.wake_skips().len(), 1);
}

#[test]
fn a_withheld_wake_with_three_queued_notifications_reports_three() {
    let tasks = Arc::new(Tasks::new());
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with(&tasks, &diagnostics);
    for task in ["t1", "t2", "t3"] {
        tasks.notifications().push(notification(task));
    }
    runner.exhaust_root_budget();
    let WakeGate::Withheld(withheld) = runner.wake_gate() else {
        panic!("an exhausted root withholds the wake turn");
    };
    assert_eq!(runner.report_wake_withheld(&withheld), Some(3));
    assert_eq!(
        diagnostics.wake_skips(),
        vec![("exhausted-for-tests".to_string(), 3)]
    );
}
