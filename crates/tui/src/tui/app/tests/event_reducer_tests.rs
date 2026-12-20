//! Tests for `App::apply_event` (`app/events.rs`) other than `user_message`:
//! streaming rows, model wait timing, usage, tool results, compaction notices
//! and approval surfaces.

use super::*;

fn event(event_type: &str) -> WireEvent {
    WireEvent {
        event_type: event_type.into(),
        ..Default::default()
    }
}

fn text_delta(text: &str) -> WireEvent {
    WireEvent {
        text: text.into(),
        ..event("text_delta")
    }
}

fn tool_event(event_type: &str, operation: &str) -> WireEvent {
    WireEvent {
        tool_name: "bash".into(),
        operation_id: operation.into(),
        ..event(event_type)
    }
}

fn finished(operation: &str, content: &str, is_error: bool) -> WireEvent {
    WireEvent {
        result: Some(otto_events::WireToolResult {
            content: content.into(),
            is_error,
            ..Default::default()
        }),
        ..tool_event("tool_call_finished", operation)
    }
}

fn rows(app: &App) -> Vec<(Option<EntryKind>, String)> {
    app.entries
        .iter()
        .map(|entry| (entry.kind, entry.raw.clone()))
        .collect()
}

fn surface_keys(app: &App) -> Vec<String> {
    app.surfaces
        .iter()
        .map(|surface| surface.model.key())
        .collect()
}

#[test]
fn compaction_lines_state_the_token_counts_that_were_reported() {
    let line = |noop, before, after| {
        compaction_line(&otto_events::WireCompaction {
            noop,
            tokens_before: before,
            estimated_tokens_after: after,
            ..Default::default()
        })
    };
    assert_eq!(line(true, Some(12_000), Some(800)), "[context] no-op");
    assert_eq!(
        line(false, Some(12_000), Some(800)),
        "[context] compacted 12k → 800 tokens"
    );
    assert_eq!(
        line(false, Some(999), None),
        "[context] compacted 999 tokens"
    );
    assert_eq!(line(false, None, Some(800)), "[context] compacted");
}

#[test]
fn compaction_and_memory_notices_become_system_rows() {
    let (mut app, _remote) = super::app();
    app.apply_event(&WireEvent {
        compaction: Some(otto_events::WireCompaction {
            tokens_before: Some(12_000),
            estimated_tokens_after: Some(800),
            ..Default::default()
        }),
        ..event("compaction_completed")
    });
    for kind in ["compaction_warning", "memory_warning"] {
        app.apply_event(&WireEvent {
            error: format!("{kind} text"),
            ..event(kind)
        });
    }
    assert_eq!(
        rows(&app),
        [
            (
                Some(EntryKind::System),
                "[context] compacted 12k → 800 tokens".to_string()
            ),
            (
                Some(EntryKind::System),
                "compaction_warning text".to_string()
            ),
            (Some(EntryKind::System), "memory_warning text".to_string()),
        ]
    );
}

/// A system notice between reply chunks does not split the reply; a closed
/// stream does, even when a notice follows the closed row.
#[test]
fn closing_streams_looks_past_trailing_notices() {
    let (mut app, _remote) = super::app();
    app.apply_event(&text_delta("first "));
    app.apply_event(&WireEvent {
        error: "context is nearly full".into(),
        ..event("compaction_warning")
    });
    app.apply_event(&text_delta("reply"));
    app.apply_event(&WireEvent {
        error: "memory is nearly full".into(),
        ..event("memory_warning")
    });
    app.end_turn();
    app.apply_event(&text_delta("next reply"));
    assert_eq!(
        rows(&app),
        [
            (Some(EntryKind::Assistant), "first reply".to_string()),
            (
                Some(EntryKind::System),
                "context is nearly full".to_string()
            ),
            (Some(EntryKind::System), "memory is nearly full".to_string()),
            (Some(EntryKind::Assistant), "next reply".to_string()),
        ]
    );
}

/// `LLM N.Ns` counts from turn start or the last tool result; streamed
/// output after a tool call starts the count again.
#[test]
fn streamed_output_after_a_tool_call_restarts_the_model_wait() {
    let (mut app, _remote) = super::app();
    app.attached = false;
    app.start_turn();
    for delta in ["text_delta", "reasoning_delta"] {
        app.apply_event(&tool_event("tool_call_started", "op_wait"));
        assert_eq!(app.model_since, None);
        app.apply_event(&event(delta));
        assert!(app.model_since.is_some(), "{delta}");
        let phase = app.thinking().unwrap().phase;
        assert!(phase.contains(" · LLM "), "{delta}: {phase}");
    }
}

#[test]
fn a_retry_without_interrupted_output_keeps_one_reply_row() {
    let (mut app, _remote) = super::app();
    app.apply_event(&text_delta("part one, "));
    app.apply_event(
        &serde_json::from_str(
            r#"{"type":"provider_retry","retry":{"attempt":1,"max_attempts":3,"interrupted_output":false}}"#,
        )
        .unwrap(),
    );
    app.apply_event(&text_delta("part two"));
    assert_eq!(
        rows(&app),
        [(Some(EntryKind::Assistant), "part one, part two".to_string())]
    );
}

fn usage_event(present: Option<bool>, cached_present: Option<bool>, input: i64) -> WireEvent {
    WireEvent {
        usage: Some(Usage {
            input_tokens: input,
            output_tokens: 1,
            ..Default::default()
        }),
        usage_present: present,
        cached_input_tokens_present: cached_present,
        ..event("provider_usage")
    }
}

#[test]
fn provider_usage_without_a_usage_report_changes_nothing() {
    let (mut app, _remote) = super::app();
    for present in [Some(false), None] {
        app.apply_event(&usage_event(present, Some(true), 7));
        assert_eq!(app.usage, Usage::default());
        assert_eq!(app.cache_breakdown_complete, None);
    }
}

/// The cache share is measured only while every usage report carried the
/// cached-token count.
#[test]
fn provider_usage_tracks_whether_every_report_had_a_cache_breakdown() {
    let (mut app, _remote) = super::app();
    app.apply_event(&usage_event(Some(true), Some(true), 10));
    assert_eq!(app.cache_breakdown_complete, Some(true));
    assert_eq!(app.usage.input_tokens, 10);
    app.apply_event(&usage_event(Some(true), None, 5));
    assert_eq!(app.cache_breakdown_complete, Some(false));
    assert_eq!(app.usage.input_tokens, 15);
    app.apply_event(&usage_event(Some(true), Some(true), 1));
    assert_eq!(app.cache_breakdown_complete, Some(false));

    let (mut app, _remote) = super::app();
    app.apply_event(&usage_event(Some(true), Some(false), 10));
    assert_eq!(app.cache_breakdown_complete, Some(false));
}

#[test]
fn a_finished_tool_call_records_its_result_in_the_tool_row() {
    let (mut app, _remote) = super::app();
    app.apply_event(&tool_event("tool_call_started", "op_done"));
    app.apply_event(&finished("op_done", "exit 1", true));
    let entry = app.entries.last().unwrap();
    assert_eq!(entry.operation_id.as_deref(), Some("op_done"));
    assert!(entry.tool_done);
    assert_eq!(entry.tool_output, "exit 1");
    assert!(entry.tool_error);
}

/// Only the local TUI measures execution time; attached replay has none.
#[test]
fn only_a_local_tool_call_gets_an_execution_duration() {
    for attached in [false, true] {
        let (mut app, _remote) = super::app();
        app.attached = attached;
        app.apply_event(&tool_event("tool_call_started", "op_time"));
        app.apply_event(&finished("op_time", "ok", false));
        let entry = app.entries.last().unwrap();
        assert!(entry.tool_done);
        assert_eq!(entry.tool_elapsed.is_some(), !attached, "{attached}");
    }
}

const BASH_APPROVAL: &str = "command needs approval\n\
    Approve in Otto: /approve ap_7\n\
    Command: \"cargo publish\"\n\
    Justification: \"release\"";

/// A local bash result that asks for approval opens the approval panel; the
/// attached TUI gets approvals as their own events instead.
#[test]
fn a_local_bash_approval_result_opens_the_approval_panel() {
    let (mut app, _remote) = super::app();
    app.attached = false;
    app.apply_event(&tool_event("tool_call_started", "op_approve"));
    app.apply_event(&finished("op_approve", BASH_APPROVAL, true));
    assert_eq!(surface_keys(&app), ["approval:ap_7"]);
    let view = app.active_view().unwrap();
    assert_eq!(view.title, "Permission approval");
    assert!(view.document.contains("cargo publish"), "{}", view.document);

    let (mut app, _remote) = super::app();
    app.attached = false;
    app.apply_event(&finished("op_plain", BASH_APPROVAL, false));
    assert!(
        surface_keys(&app).is_empty(),
        "a successful result asks nothing"
    );

    let (mut app, _remote) = super::app();
    app.attached = true;
    app.apply_event(&finished("op_attached", BASH_APPROVAL, true));
    assert!(surface_keys(&app).is_empty());
}

fn requested(request: Option<otto_core::approval::Request>) -> WireEvent {
    WireEvent {
        approval: request,
        approval_id: "ap_legacy".into(),
        command: "rm -r build".into(),
        justification: "clean".into(),
        ..event(APPROVAL_REQUESTED)
    }
}

#[test]
fn an_approval_request_opens_a_panel_only_while_a_human_decision_is_pending() {
    let (mut app, _remote) = super::app();
    app.apply_event(&requested(None));
    assert_eq!(surface_keys(&app), ["approval:ap_legacy"]);
    assert_eq!(app.active_view().unwrap().title, "Permission approval");

    let (mut app, _remote) = super::app();
    app.apply_event(&requested(Some(approval("a1"))));
    assert_eq!(surface_keys(&app), ["approval:a1"]);

    let (mut app, _remote) = super::app();
    let mut decided = approval("a1");
    decided.state = otto_core::approval::State::Approved;
    app.apply_event(&requested(Some(decided)));
    assert!(surface_keys(&app).is_empty());
}

fn panel_and_approval(app: &mut App) {
    app.transition(
        0,
        Transition::Push(probe(
            "panel",
            View::default(),
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    app.apply_event(&requested(Some(approval("a1"))));
    assert_eq!(surface_keys(app), ["panel", "approval:a1"]);
}

#[test]
fn an_approval_decided_elsewhere_closes_only_its_panel() {
    let (mut app, _remote) = super::app();
    panel_and_approval(&mut app);
    app.apply_event(&WireEvent {
        approval_id: "a1".into(),
        decision: "approved".into(),
        ..event(APPROVAL_DECIDED)
    });
    assert_eq!(surface_keys(&app), ["panel"]);
    assert_eq!(
        app.entries.last().unwrap().raw,
        "Approval a1 decided elsewhere: approved"
    );
}

fn changed(app: &mut App, request: &otto_core::approval::Request) {
    app.apply_event(&WireEvent {
        approval: Some(request.clone()),
        ..event("approval_changed")
    });
}

#[test]
fn a_changed_pending_approval_opens_its_panel_unless_dismissed() {
    let (mut app, _remote) = super::app();
    changed(&mut app, &approval("a1"));
    assert_eq!(surface_keys(&app), ["approval:a1"]);

    let (mut app, _remote) = super::app();
    app.hidden_approvals.insert("a1".into());
    changed(&mut app, &approval("a1"));
    assert!(
        surface_keys(&app).is_empty(),
        "Esc left it pending and hidden"
    );

    let (mut app, _remote) = super::app();
    let mut decided = approval("a1");
    decided.state = otto_core::approval::State::Rejected;
    changed(&mut app, &decided);
    assert!(
        surface_keys(&app).is_empty(),
        "a resolved notice is informational"
    );
}

#[test]
fn a_changed_pending_approval_opens_above_another_panel() {
    let (mut app, _remote) = super::app();
    app.transition(
        0,
        Transition::Push(probe(
            "panel",
            View::default(),
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    changed(&mut app, &approval("a1"));
    assert_eq!(surface_keys(&app), ["panel", "approval:a1"]);
}

#[test]
fn a_resolved_approval_closes_only_its_own_panel() {
    let (mut app, _remote) = super::app();
    panel_and_approval(&mut app);
    let mut decided = approval("a1");
    decided.state = otto_core::approval::State::Approved;
    changed(&mut app, &decided);
    assert_eq!(surface_keys(&app), ["panel"]);
}
