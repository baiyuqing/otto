use super::*;
use otto_runtime::workflow::observer::{
    ApprovalRequest, AttemptSummary, Event, StepDetail, StepSource,
};

fn step_detail(step: &str, status: &str, attempt: u32) -> StepDetail {
    StepDetail {
        run: "a".into(),
        step: step.into(),
        kind: "agent".into(),
        status: status.into(),
        attempt,
        prompt: String::new(),
        prompt_truncated: false,
        result: String::new(),
        result_truncated: false,
        source: None,
        attempts: Vec::new(),
        attempts_truncated: false,
        approval: None,
        events: Vec::new(),
        events_truncated: false,
    }
}

fn two_steps(first_status: &str) -> Page {
    page_with(vec![
        node("s1", &[], first_status),
        node("s2", &["s1"], "pending"),
    ])
}

fn now(run: &str, step: &str) -> StepFetch {
    StepFetch::Now {
        run: run.into(),
        step: step.into(),
    }
}

fn refresh(run: &str, step: &str) -> StepFetch {
    StepFetch::Refresh {
        run: run.into(),
        step: step.into(),
    }
}

#[test]
fn step_fetch_follows_selection_and_settled_rule() {
    let mut page = two_steps("running");
    assert_eq!(page.step_fetch(), now("a", "s1"));
    page.apply_step("a", "s1", Some(step_detail("s1", "running", 1)));
    assert_eq!(page.step_fetch(), refresh("a", "s1"));

    // The node became terminal: the loaded detail is still "running".
    page.apply_detail(
        "a",
        Some(detail(
            "a",
            vec![node("s1", &[], "succeeded"), node("s2", &["s1"], "pending")],
        )),
    );
    assert_eq!(page.step_fetch(), refresh("a", "s1"));
    page.apply_step("a", "s1", Some(step_detail("s1", "succeeded", 1)));
    assert_eq!(page.step_fetch(), StepFetch::None);

    // A new attempt of the same step needs another read.
    let mut retried = node("s1", &[], "succeeded");
    retried.attempt = 2;
    page.apply_detail(
        "a",
        Some(detail("a", vec![retried, node("s2", &["s1"], "pending")])),
    );
    assert_eq!(page.step_fetch(), refresh("a", "s1"));

    // Another step starts with an immediate request.
    page.key(KeyCode::Right);
    assert_eq!(page.node.as_deref(), Some("s2"));
    assert_eq!(page.step_fetch(), now("a", "s2"));
    // A reply for the previous step is ignored.
    page.apply_step("a", "s1", Some(step_detail("s1", "succeeded", 2)));
    assert_eq!(page.step_fetch(), now("a", "s2"));
    page.set_step_error("a", "s1", "late".into());
    assert_eq!(page.step_fetch(), now("a", "s2"));
    page.set_step_error("a", "s2", "boom".into());
    assert_eq!(page.step_fetch(), refresh("a", "s2"));
}

#[test]
fn step_fetch_is_none_without_selected_step() {
    assert_eq!(Page::default().step_fetch(), StepFetch::None);
}

#[test]
fn step_pane_shows_loading_error_and_not_found() {
    let mut page = two_steps("running");
    assert!(draw(&mut page, 140, 30).contains("Loading step details…"));
    page.set_step_error("a", "s1", "boom".into());
    let text = draw(&mut page, 140, 30);
    assert!(text.contains("Step details unavailable: boom"));
    page.apply_step("a", "s1", None);
    let text = draw(&mut page, 140, 30);
    assert!(text.contains("Step not found"));
    assert!(!text.contains("unavailable"));
}

fn full_detail() -> StepDetail {
    let mut d = step_detail("s1", "failed", 2);
    d.attempts = vec![
        AttemptSummary {
            attempt: 1,
            status: "failed".into(),
            started_at: "2026-11-30T11:30:05Z".into(),
            finished_at: Some("2026-11-30T11:30:17Z".into()),
            elapsed_secs: Some(12),
            error: "connection refused\nsecond line".into(),
        },
        AttemptSummary {
            attempt: 2,
            status: "running".into(),
            started_at: "2026-11-30T11:40:00Z".into(),
            finished_at: None,
            elapsed_secs: Some(65),
            error: String::new(),
        },
    ];
    d.attempts_truncated = true;
    d.approval = Some(ApprovalRequest {
        id: "r1".into(),
        status: "approved".into(),
        prompt: "Deploy?\nsecond prompt line".into(),
        prompt_truncated: true,
        created_at: "2026-11-30T11:31:00Z".into(),
        responded_at: Some("2026-11-30T11:32:00Z".into()),
    });
    d.source = Some(StepSource {
        run_id: "0123456789abcdef".into(),
        step_id: "build".into(),
        attempt: Some(2),
    });
    d.prompt = "write code\nfast".into();
    d.prompt_truncated = true;
    d.result = "done\nok".into();
    d.events = vec![Event {
        seq: 3,
        occurred_at: "2026-11-30T11:30:05Z".into(),
        kind: "step_started".into(),
        step_id: "s1".into(),
        status: "running".into(),
    }];
    d.events_truncated = true;
    d
}

#[test]
fn full_screen_details_render_every_section() {
    let mut page = two_steps("failed");
    page.apply_step("a", "s1", Some(full_detail()));
    page.key(KeyCode::Enter);
    let text = draw(&mut page, 140, 70);
    for expected in [
        "Attempts",
        "earlier attempts not shown",
        "#1 ✕ 11:30:05 12s",
        "  connection refused",
        "#2 ▶ 11:40:00 1m05s",
        "Approval",
        "approved · requested 11:31:00 · answered 11:32:00",
        "Deploy?",
        "second prompt line",
        "Source",
        "result reused from run 0123456789ab step build attempt 2",
        "Prompt",
        "write code",
        "Result",
        "done",
        "Events",
        "earlier events not shown",
        "11:30:05 step_started running",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in\n{text}");
    }
    assert!(!text.contains("second line"), "only the first error line");
    // Prompt of the approval and prompt of the step are both truncated.
    assert_eq!(text.matches("… (first 2,048 characters)").count(), 2);
}

#[test]
fn step_text_fields_are_control_safe() {
    let mut page = two_steps("failed");
    let mut d = step_detail("s1", "failed", 1);
    d.prompt = "p\u{1b}[31mred\u{7}".into();
    d.result = "r\u{1b}]0;title\u{7}x\r\ny".into();
    d.approval = Some(ApprovalRequest {
        id: "r1".into(),
        status: "pending\u{1b}".into(),
        prompt: "ok?\u{1b}[2J".into(),
        prompt_truncated: false,
        created_at: "2026-11-30T11:31:00Z".into(),
        responded_at: None,
    });
    d.attempts = vec![AttemptSummary {
        attempt: 1,
        status: "failed".into(),
        started_at: "2026-11-30T11:30:05Z".into(),
        finished_at: None,
        elapsed_secs: None,
        error: "e\u{1b}[0m".into(),
    }];
    page.apply_step("a", "s1", Some(d));
    page.key(KeyCode::Enter);
    let text = draw(&mut page, 140, 50);
    assert!(!text.chars().any(|c| c.is_control() && c != '\n'));
    assert!(text.contains("[31mred"));
    assert!(text.contains("ok?"));
}
