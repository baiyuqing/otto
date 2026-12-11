use super::*;
use otto_runtime::workflow::observer::{AttemptSummary, StepDetail};
use otto_runtime::{
    subagent::tasks::observed::{ObserverEntry, ObserverEntryKind},
    workflow::observer::{StepTranscript, TranscriptState},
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

fn entry(kind: ObserverEntryKind, text: &str) -> ObserverEntry {
    ObserverEntry {
        kind,
        text: text.into(),
        tool_name: String::new(),
        tool_args: String::new(),
        tool_output: String::new(),
        tool_done: false,
        tool_error: false,
    }
}

fn tool(name: &str, args: &str, output: &str, done: bool, error: bool) -> ObserverEntry {
    ObserverEntry {
        tool_name: name.into(),
        tool_args: args.into(),
        tool_output: output.into(),
        tool_done: done,
        tool_error: error,
        ..entry(ObserverEntryKind::Tool, "")
    }
}

fn transcript(step: &str, attempt: u32, entries: Vec<ObserverEntry>) -> StepTranscript {
    StepTranscript {
        run: "a".into(),
        step: step.into(),
        attempt,
        state: TranscriptState::Available,
        entries,
        truncated: false,
    }
}

fn running_page() -> Page {
    page_with(vec![
        node("s1", &[], "running"),
        node("s2", &["s1"], "pending"),
    ])
}

#[test]
fn transcript_fetch_follows_selection_status_and_attempt() {
    let mut page = running_page();
    assert_eq!(page.transcript_fetch(), now("a", "s1"));
    page.apply_transcript("a", "s1", Some(transcript("s1", 1, Vec::new())));
    assert_eq!(page.transcript_fetch(), refresh("a", "s1"));

    // Terminal with the same attempt: the loaded transcript is final.
    page.apply_detail(
        "a",
        Some(detail(
            "a",
            vec![node("s1", &[], "failed"), node("s2", &["s1"], "pending")],
        )),
    );
    assert_eq!(page.transcript_fetch(), StepFetch::None);

    // A new attempt needs an immediate read.
    let mut retried = node("s1", &[], "running");
    retried.attempt = 2;
    page.apply_detail(
        "a",
        Some(detail("a", vec![retried, node("s2", &["s1"], "pending")])),
    );
    assert_eq!(page.transcript_fetch(), now("a", "s1"));
    // The old attempt's transcript is not shown for the new attempt.
    assert!(draw(&mut page, 140, 40).contains("Loading activity…"));

    // Another step starts with an immediate request; a reply for the
    // previous step is ignored.
    page.key(KeyCode::Right);
    assert_eq!(page.node.as_deref(), Some("s2"));
    assert_eq!(page.transcript_fetch(), now("a", "s2"));
    page.apply_transcript("a", "s1", Some(transcript("s1", 2, Vec::new())));
    page.set_transcript_error("a", "s1", "late".into());
    assert_eq!(page.transcript_fetch(), now("a", "s2"));
    page.set_transcript_error("a", "s2", "boom".into());
    assert_eq!(page.transcript_fetch(), refresh("a", "s2"));
}

#[test]
fn transcript_fetch_skips_approval_steps_and_attempt_zero() {
    assert_eq!(Page::default().transcript_fetch(), StepFetch::None);
    let mut approval = node("s1", &[], "waiting");
    approval.kind = "approval".into();
    let mut unstarted = node("s2", &["s1"], "pending");
    unstarted.attempt = 0;
    let mut page = page_with(vec![approval, unstarted]);
    assert_eq!(page.transcript_fetch(), StepFetch::None);
    assert!(!draw(&mut page, 140, 40).contains("Activity"));
    page.key(KeyCode::Right);
    assert_eq!(page.node.as_deref(), Some("s2"));
    assert_eq!(page.transcript_fetch(), StepFetch::None);
    assert!(!draw(&mut page, 140, 40).contains("Activity"));
}

#[test]
fn settled_transcript_that_was_not_found_is_not_polled() {
    let mut page = page_with(vec![node("s1", &[], "failed")]);
    page.apply_transcript("a", "s1", None);
    assert_eq!(page.transcript_fetch(), StepFetch::None);
    assert!(draw(&mut page, 140, 40).contains("Transcript unavailable"));
    let mut page = running_page();
    page.apply_transcript("a", "s1", None);
    assert_eq!(page.transcript_fetch(), refresh("a", "s1"));
}

#[test]
fn activity_shows_loading_error_and_missing_text() {
    let mut page = running_page();
    let text = draw(&mut page, 140, 40);
    assert!(text.contains("Activity") && text.contains("Loading activity…"));
    page.set_transcript_error("a", "s1", "boom".into());
    assert!(draw(&mut page, 140, 40).contains("Activity unavailable: boom"));
    let mut missing = transcript("s1", 1, vec![entry(ObserverEntryKind::Assistant, "hidden")]);
    missing.state = TranscriptState::Missing;
    page.apply_transcript("a", "s1", Some(missing));
    let text = draw(&mut page, 140, 40);
    assert!(text.contains("Transcript unavailable"));
    assert!(!text.contains("hidden"));
}

#[test]
fn activity_renders_entries_between_error_and_attempts() {
    let mut failed = node("s1", &[], "failed");
    failed.error = "step broke".into();
    let mut page = page_with(vec![failed]);
    let entries = vec![
        entry(ObserverEntryKind::Assistant, "first line\nsecond line"),
        tool(
            "bash",
            "ls -la\nsecond arg line",
            "total 0\nmore",
            true,
            false,
        ),
        tool("read", "/missing", "no such file\nmore", true, true),
        tool("grep", "needle", "", false, false),
        entry(ObserverEntryKind::Error, "model error\nignored"),
        entry(ObserverEntryKind::System, "note\nignored"),
    ];
    let mut t = transcript("s1", 1, entries);
    t.truncated = true;
    page.apply_transcript("a", "s1", Some(t));
    let mut detail = step_detail("s1", "failed", 1);
    detail.attempts = vec![AttemptSummary {
        attempt: 1,
        status: "failed".into(),
        started_at: "2026-11-30T11:30:05Z".into(),
        finished_at: None,
        elapsed_secs: None,
        error: String::new(),
    }];
    page.apply_step("a", "s1", Some(detail));
    page.key(KeyCode::Enter);
    let text = draw(&mut page, 140, 60);
    for expected in [
        "earlier activity not shown",
        "first line",
        "second line",
        "→ bash ls -la",
        "  ✓ total 0",
        "→ read /missing",
        "  ✕ no such file",
        "→ grep needle",
        "  … running",
        "model error",
        "note",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in\n{text}");
    }
    for hidden in ["second arg line", "more", "ignored"] {
        assert!(!text.contains(hidden), "{hidden:?} shown in\n{text}");
    }
    let position = |needle: &str| text.find(needle).unwrap();
    assert!(position("Error") < position("Activity"));
    assert!(position("Activity") < position("Attempts"));
}

#[test]
fn activity_keeps_the_last_twenty_entries_and_cuts_long_assistant_text() {
    let mut page = page_with(vec![node("s1", &[], "succeeded")]);
    let mut entries: Vec<ObserverEntry> = (0..25)
        .map(|n| entry(ObserverEntryKind::System, &format!("entry-{n:02}")))
        .collect();
    entries.push(entry(
        ObserverEntryKind::Assistant,
        &(1..=9)
            .map(|n| format!("long-{n}"))
            .collect::<Vec<_>>()
            .join("\n"),
    ));
    page.apply_transcript("a", "s1", Some(transcript("s1", 1, entries)));
    page.key(KeyCode::Enter);
    let text = draw(&mut page, 140, 60);
    assert!(text.contains("earlier activity not shown"));
    // 26 entries: the 6 oldest system entries are dropped.
    assert!(!text.contains("entry-05") && text.contains("entry-06"));
    assert!(text.contains("entry-24"));
    assert!(text.contains("long-6") && !text.contains("long-7"));
    assert!(text.lines().any(|row| row.trim() == "…"), "{text}");
}

#[test]
fn activity_text_is_control_safe() {
    let mut page = page_with(vec![node("s1", &[], "succeeded")]);
    let entries = vec![
        entry(ObserverEntryKind::Assistant, "a\u{1b}[31mred\u{7}\r\nnext"),
        tool(
            "ba\u{1b}sh",
            "x\u{1b}]0;t\u{7}y",
            "o\u{1b}[2Jk",
            true,
            false,
        ),
        entry(ObserverEntryKind::Error, "e\u{1b}[0m"),
    ];
    page.apply_transcript("a", "s1", Some(transcript("s1", 1, entries)));
    page.key(KeyCode::Enter);
    let text = draw(&mut page, 140, 40);
    assert!(!text.chars().any(|c| c.is_control() && c != '\n'));
    assert!(text.contains("[31mred") && text.contains("next") && text.contains("[2Jk"));
}
