use super::*;

fn open_goal() -> Goal {
    Goal::new_draft(1, "Ship".into(), vec!["A".into(), "B".into()], 2)
        .unwrap()
        .activate(None)
        .unwrap()
}

fn json(goal: &Goal) -> String {
    serde_json::to_string(goal).unwrap()
}

const HEAD: &str = r#"{"revision":1,"objective":"Ship","criteria":["A","B"],"#;

#[test]
fn each_phase_serializes_to_the_flat_record() {
    let draft = Goal::draft("Ship".into());
    assert_eq!(
        json(&draft),
        r#"{"revision":1,"objective":"Ship","criteria":[],"status":"draft","execution":"awaiting_user","max_retries":2,"retries":0,"note":"","evidence":[],"waiting_children":[],"child_ids":[]}"#
    );
    let ready = open_goal();
    assert_eq!(
        json(&ready),
        format!(
            r#"{HEAD}"status":"open","execution":"ready","max_retries":2,"retries":0,"note":"","evidence":[],"waiting_children":[],"child_ids":[]}}"#
        )
    );
    let waiting = ready
        .wait_for_children(vec!["t1".into(), "t2".into()])
        .unwrap();
    assert_eq!(
        json(&waiting),
        format!(
            r#"{HEAD}"status":"open","execution":"waiting_children","max_retries":2,"retries":0,"note":"","evidence":[],"waiting_children":["t1","t2"],"child_ids":[]}}"#
        )
    );
    let blocked = ready.block("needs key".into()).unwrap();
    assert_eq!(
        json(&blocked),
        format!(
            r#"{HEAD}"status":"open","execution":"blocked","max_retries":2,"retries":0,"note":"needs key","evidence":[],"waiting_children":[],"child_ids":[]}}"#
        )
    );
    let retried = blocked.retry("other way".into()).unwrap();
    let achieved = retried
        .achieve(vec!["user:1".into(), "user:2".into()])
        .unwrap();
    assert_eq!(
        json(&achieved),
        format!(
            r#"{HEAD}"status":"achieved","execution":"ended","max_retries":2,"retries":1,"note":"other way","evidence":["user:1","user:2"],"waiting_children":[],"child_ids":[]}}"#
        )
    );
    let failed = ready.fail("gave up".into()).unwrap();
    assert_eq!(
        json(&failed),
        format!(
            r#"{HEAD}"status":"failed","execution":"ended","max_retries":2,"retries":0,"note":"gave up","evidence":[],"waiting_children":[],"child_ids":[]}}"#
        )
    );
    let cancelled = draft.cancel(String::new()).unwrap();
    assert_eq!(
        json(&cancelled),
        concat!(
            r#"{"revision":1,"objective":"Ship","criteria":[],"status":"cancelled","#,
            r#""execution":"ended","max_retries":2,"retries":0,"#,
            r#""note":"Cancelled at user request","evidence":[],"waiting_children":[],"child_ids":[]}"#
        )
    );
    let linked = ready
        .link_child("c1".into())
        .unwrap()
        .pause("hold".into())
        .unwrap();
    assert_eq!(
        json(&linked),
        format!(
            r#"{HEAD}"status":"open","execution":"paused","max_retries":2,"retries":0,"note":"hold","evidence":[],"waiting_children":[],"child_ids":["c1"]}}"#
        )
    );
    for goal in [
        draft, ready, waiting, blocked, retried, achieved, failed, cancelled, linked,
    ] {
        assert_eq!(serde_json::from_str::<Goal>(&json(&goal)).unwrap(), goal);
    }
}

fn record(status: &str, execution: &str, note: &str, evidence: &str, waiting: &str) -> String {
    format!(
        r#"{HEAD}"status":"{status}","execution":"{execution}","max_retries":2,"retries":0,"note":"{note}","evidence":{evidence},"waiting_children":{waiting},"child_ids":[]}}"#
    )
}

#[test]
fn deserialization_rejects_each_invalid_combination() {
    let accepted = [
        record("open", "ready", "", "[]", "[]"),
        record("open", "waiting_children", "", "[]", r#"["t"]"#),
        record("achieved", "ended", "", r#"["e1","e2"]"#, "[]"),
        record("failed", "ended", "why", "[]", "[]"),
        record("cancelled", "ended", "why", "[]", "[]"),
    ];
    for text in &accepted {
        assert!(serde_json::from_str::<Goal>(text).is_ok(), "{text}");
    }
    let rejected = [
        // Draft not awaiting the user.
        record("draft", "ready", "", "[]", "[]"),
        // Open without criteria.
        record("open", "ready", "", "[]", "[]").replace(r#"["A","B"]"#, "[]"),
        // Open and ended.
        record("open", "ended", "", "[]", "[]"),
        // Achieved without ended, without evidence, with partial evidence.
        record("achieved", "ready", "", r#"["e1","e2"]"#, "[]"),
        record("achieved", "ended", "", "[]", "[]"),
        record("achieved", "ended", "", r#"["e1"]"#, "[]"),
        // Failed and cancelled without ended or without a note.
        record("failed", "ready", "why", "[]", "[]"),
        record("failed", "ended", "", "[]", "[]"),
        record("cancelled", "ended", "  ", "[]", "[]"),
        record("cancelled", "paused", "why", "[]", "[]"),
        // Waiting children without ids, and ids without waiting.
        record("open", "waiting_children", "", "[]", "[]"),
        record("open", "ready", "", "[]", r#"["t"]"#),
        record("failed", "ended", "why", "[]", r#"["t"]"#),
        // Retries above the cap.
        format!(
            r#"{HEAD}"status":"open","execution":"ready","max_retries":1,"retries":2,"note":"","evidence":[],"waiting_children":[],"child_ids":[]}}"#
        ),
        // Unknown field.
        record("open", "ready", "", "[]", "[]").replace("\"retries\"", "\"extra\":1,\"retries\""),
        // Over-long id.
        record(
            "open",
            "waiting_children",
            "",
            "[]",
            &format!(r#"["{}"]"#, "x".repeat(129)),
        ),
    ];
    for text in &rejected {
        assert!(serde_json::from_str::<Goal>(text).is_err(), "{text}");
    }
}

#[test]
fn transitions_check_their_phase_precondition() {
    let draft = Goal::draft("Ship".into());
    assert_eq!(draft.block("n".into()), Err(GoalError::Transition));
    assert_eq!(draft.achieve(vec![]), Err(GoalError::Transition));
    assert_eq!(draft.activate(None), Err(GoalError::Invalid), "no criteria");
    let ready = open_goal();
    assert_eq!(ready.activate(None), Err(GoalError::Transition));
    assert_eq!(ready.block(" ".into()), Err(GoalError::Transition));
    assert_eq!(ready.achieve(vec!["e".into()]), Err(GoalError::Invalid));
    assert_eq!(ready.resume(String::new()), Err(GoalError::Transition));
    let paused = ready.pause(String::new()).unwrap();
    assert_eq!(paused.pause(String::new()), Err(GoalError::Transition));
    assert_eq!(paused.interrupt("x".into()), Err(GoalError::Transition));
    assert_eq!(
        paused.resume(String::new()).unwrap().open_execution(),
        Some(&OpenExecution::Ready)
    );
    assert_eq!(ready.wait_for_children(vec![]), Err(GoalError::Transition));
    assert_eq!(ready.wake(), Err(GoalError::Transition));
    let waiting = ready.wait_for_children(vec!["t".into()]).unwrap();
    assert_eq!(
        waiting.wake().unwrap().open_execution(),
        Some(&OpenExecution::Ready)
    );
    assert_eq!(
        waiting.pause(String::new()).unwrap().waiting_children(),
        &[] as &[String]
    );
    let failed = ready.fail("n".into()).unwrap();
    assert_eq!(failed.cancel("n".into()), Err(GoalError::Transition));
    assert_eq!(failed.resume(String::new()), Err(GoalError::Transition));
}

#[test]
fn retry_consumes_the_cap_and_requires_a_new_note() {
    let interrupted = open_goal().interrupt("stopped".into()).unwrap();
    assert_eq!(
        interrupted.retry("stopped".into()),
        Err(GoalError::Transition)
    );
    assert_eq!(interrupted.retry(String::new()), Err(GoalError::Transition));
    let once = interrupted.retry("again".into()).unwrap();
    assert_eq!(once.retries(), 1);
    let twice = once
        .interrupt("x".into())
        .unwrap()
        .retry("y".into())
        .unwrap();
    assert_eq!(twice.retries(), 2);
    let capped = twice.interrupt("z".into()).unwrap();
    let exhausted = capped.retry("ignored".into()).unwrap();
    assert_eq!(
        exhausted.open_execution(),
        Some(&OpenExecution::RetryExhausted)
    );
    assert_eq!(exhausted.retries(), 2);
    assert_eq!(
        capped
            .retry_exhausted("no more".into())
            .unwrap()
            .open_execution(),
        Some(&OpenExecution::RetryExhausted)
    );
    assert_eq!(
        open_goal().retry_exhausted("n".into()),
        Err(GoalError::Transition)
    );
}

#[test]
fn bounds_are_enforced_by_constructors_and_transitions() {
    assert_eq!(
        Goal::new_draft(1, " ".into(), vec![], 2),
        Err(GoalError::Invalid)
    );
    assert_eq!(
        Goal::new_draft(1, "x".into(), vec!["c".into(); 13], 2),
        Err(GoalError::Invalid)
    );
    assert_eq!(open_goal().pause("x".repeat(2001)), Err(GoalError::Invalid));
    assert_eq!(open_goal().fail("x".repeat(2001)), Err(GoalError::Invalid));
    assert_eq!(
        open_goal().link_child(String::new()),
        Err(GoalError::Invalid)
    );
    assert_eq!(
        open_goal().wait_for_children(vec!["x".repeat(129)]),
        Err(GoalError::Invalid)
    );
    let mut max = open_goal().bump_revision().unwrap();
    max.revision = u64::MAX;
    assert!(max.bump_revision().is_none());
}

#[test]
fn goal_error_display_names_the_refusal() {
    assert_eq!(
        GoalError::Transition.to_string(),
        "goal transition is not allowed in the current phase"
    );
    assert_eq!(
        GoalError::Invalid.to_string(),
        "goal violates a length, count or phase bound"
    );
}

#[test]
fn waiting_ids_contain_exactly_the_listed_ids() {
    let ids = WaitingIds::new(vec!["t1".into(), "t2".into()]).unwrap();
    assert!(ids.contains("t1"));
    assert!(ids.contains("t2"));
    assert!(!ids.contains("t3"));
    assert!(!ids.contains("t"));
}

#[test]
fn accessors_return_the_stored_fields() {
    let draft = Goal::new_draft(7, "Ship".into(), vec!["A".into(), "B".into()], 3).unwrap();
    assert_eq!(draft.revision(), 7);
    assert_eq!(draft.objective(), "Ship");
    assert_eq!(draft.criteria(), ["A".to_owned(), "B".to_owned()]);
    assert_eq!(draft.max_retries(), 3);
    assert_eq!(draft.retries(), 0);
    assert_eq!(draft.child_ids(), &[] as &[String]);
    let linked = draft
        .activate(None)
        .unwrap()
        .link_child("c1".into())
        .unwrap()
        .link_child("c2".into())
        .unwrap();
    assert_eq!(linked.child_ids(), ["c1".to_owned(), "c2".to_owned()]);
    let waiting = linked
        .wait_for_children(vec!["t1".into(), "t2".into()])
        .unwrap();
    assert_eq!(
        waiting.waiting_children(),
        ["t1".to_owned(), "t2".to_owned()]
    );
}

#[test]
fn revision_zero_is_invalid() {
    assert_eq!(
        Goal::new_draft(0, "Ship".into(), vec!["A".into()], 2),
        Err(GoalError::Invalid)
    );
    let text =
        record("open", "ready", "", "[]", "[]").replace(r#""revision":1"#, r#""revision":0"#);
    assert_rejected_as_invalid(&text);
}

/// serde reports the `TryFrom` error through its `Display` text.
fn assert_rejected_as_invalid(text: &str) {
    let error = serde_json::from_str::<Goal>(text).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("goal violates a length, count or phase bound"),
        "{text}: {error}"
    );
}

#[test]
fn deserialization_rejects_data_that_the_phase_does_not_carry() {
    let draft = record("draft", "awaiting_user", "", "[]", "[]");
    assert_eq!(
        serde_json::from_str::<Goal>(&draft).unwrap(),
        Goal::new_draft(1, "Ship".into(), vec!["A".into(), "B".into()], 2).unwrap()
    );
    for text in [
        // A draft carries no note, evidence or waiting ids.
        record("draft", "awaiting_user", "why", "[]", "[]"),
        record("draft", "awaiting_user", "", r#"["e1","e2"]"#, "[]"),
        record("draft", "awaiting_user", "", "[]", r#"["t"]"#),
        // An open goal carries no evidence, also while waiting for children.
        record("open", "waiting_children", "", r#"["e1","e2"]"#, r#"["t"]"#),
        // Only an open goal waits for children.
        record("achieved", "ended", "", r#"["e1","e2"]"#, r#"["t"]"#),
        // A cancelled goal carries no evidence or waiting ids.
        record("cancelled", "ended", "why", r#"["e1"]"#, "[]"),
        record("cancelled", "ended", "why", "[]", r#"["t"]"#),
    ] {
        assert_rejected_as_invalid(&text);
    }
}
