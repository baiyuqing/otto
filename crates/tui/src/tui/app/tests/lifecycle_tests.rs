//! Tests for status reads, history refresh, turn end and the retry action
//! (`app/lifecycle.rs`), and for the cache-breakdown state of a loaded session.

use super::*;
use otto_core::approval::{ApprovalMode, ApprovalSettings};
use otto_core::model::{Block, BlockType, Role};

fn status(info: Info) -> backend::LocalStatus {
    backend::LocalStatus {
        info,
        tasks: Vec::new(),
        skill_names: Vec::new(),
        unresolved_input_ids: Vec::new(),
    }
}

fn user(text: &str) -> Message {
    otto_assembly::fixtures::user(text)
}

fn assistant_with_usage(usage: Usage) -> Message {
    Message {
        role: Role::Assistant,
        blocks: vec![Block {
            block_type: BlockType::Text,
            text: "reply".into(),
            ..Default::default()
        }],
        usage: Some(usage),
        ..Default::default()
    }
}

fn steer_ids(app: &App) -> Vec<u64> {
    app.pending_steers.iter().map(|steer| steer.id).collect()
}

/// While idle, the status read replaces the whole session info, so a change
/// of any info field needs a redraw.
#[test]
fn an_idle_status_read_reports_a_change_of_any_info_field() {
    let (mut app, _remote) = app();
    assert!(!app.apply_local_status(status(app.info.clone())));
    let mut info = app.info.clone();
    info.session_name = "renamed".into();
    assert!(app.apply_local_status(status(info)));
    assert_eq!(app.info.session_name, "renamed");
}

/// During a turn the status read takes only the recorded usage and the
/// approval state, and reports a redraw exactly when one of them changed.
#[test]
fn a_busy_status_read_reports_only_recorded_usage_and_approval_changes() {
    let (mut app, _remote) = app();
    app.start_turn();
    assert!(!app.apply_local_status(status(app.info.clone())));

    let mut info = app.info.clone();
    info.recorded_usage = Some(otto_usage::RecordedUsage::default());
    assert!(app.apply_local_status(status(info)));
    assert_eq!(
        app.info.recorded_usage,
        Some(otto_usage::RecordedUsage::default())
    );

    let mut info = app.info.clone();
    info.approval_mode = ApprovalMode::Manual;
    assert!(app.apply_local_status(status(info)));
    assert_eq!(app.info.approval_mode, ApprovalMode::Manual);

    let mut info = app.info.clone();
    info.approval_settings = ApprovalSettings::from_mode(ApprovalMode::Yolo);
    assert_ne!(info.approval_settings, app.info.approval_settings);
    assert!(app.apply_local_status(status(info)));
    assert_eq!(
        app.info.approval_settings,
        ApprovalSettings::from_mode(ApprovalMode::Yolo)
    );

    let mut info = app.info.clone();
    info.session_name = "not taken while busy".into();
    assert!(!app.apply_local_status(status(info)));
    assert_eq!(app.info.session_name, "");
}

/// A turn end drops the guidance rows that were never delivered and keeps a
/// delivered row until its user message arrives.
#[test]
fn a_turn_end_keeps_only_delivered_guidance_rows() {
    let (mut app, _remote) = app();
    app.start_turn();
    app.pending_steers = vec![
        steer(1, "delivered guidance", Status::Delivered),
        steer(2, "queued guidance", Status::Queued),
    ];
    app.end_turn();
    assert_eq!(steer_ids(&app), [1]);
}

fn tool_result(call: &str, operation: &str) -> Block {
    Block {
        block_type: BlockType::ToolResult,
        tool_call_id: call.into(),
        operation_metadata: Some(otto_core::model::ToolResultMetadata {
            operation_id: Some(otto_core::model::OperationId::new(operation).unwrap()),
            disposition: otto_core::model::OperationDisposition::Succeeded,
            effect_certainty: otto_core::model::EffectCertainty::Completed,
            stop_reason: None,
        }),
        ..Default::default()
    }
}

fn elapsed(app: &App, operation: &str) -> Option<Duration> {
    app.entries
        .iter()
        .find(|entry| entry.operation_id.as_deref() == Some(operation))
        .and_then(|entry| entry.tool_elapsed)
}

#[test]
fn a_same_session_refresh_keeps_each_tool_duration_by_its_operation() {
    let history = vec![Message {
        role: Role::Tool,
        blocks: vec![tool_result("call_a", "op_a"), tool_result("call_b", "op_b")],
        ..Default::default()
    }];
    let remote = Remote::offline(history);
    let mut app = App::new(&Backend::Attach(&remote));
    for entry in &mut app.entries {
        entry.tool_elapsed = match entry.operation_id.as_deref() {
            Some("op_a") => Some(Duration::from_secs(3)),
            Some("op_b") => Some(Duration::from_secs(5)),
            _ => None,
        };
    }
    app.refresh(&Backend::Attach(&remote));
    assert_eq!(elapsed(&app, "op_a"), Some(Duration::from_secs(3)));
    assert_eq!(elapsed(&app, "op_b"), Some(Duration::from_secs(5)));
}

#[test]
fn the_last_llm_duration_survives_a_same_session_refresh_only() {
    let (mut app, remote) = app();
    app.last_llm = Some(Duration::from_millis(1500));
    app.refresh(&Backend::Attach(&remote));
    assert_eq!(app.last_llm, Some(Duration::from_millis(1500)));
    app.info.session_id = "previous-session".into();
    app.refresh(&Backend::Attach(&remote));
    assert_eq!(app.last_llm, None);
}

/// `NEW MESSAGES BELOW` is offered only to a scrolled viewport, and only when
/// the refreshed history has more user rows than the transcript showed.
#[test]
fn a_refresh_flags_new_messages_only_for_added_user_rows_in_a_scrolled_view() {
    let remote = Remote::offline(vec![user("from another client")]);

    let mut following = App::new(&Backend::Attach(&remote));
    following.entries.clear();
    following.refresh(&Backend::Attach(&remote));
    assert!(!following.new_messages, "a bottom-following view shows it");

    let mut scrolled = App::new(&Backend::Attach(&remote));
    scrolled.entries.clear();
    scrolled.scroll = Some(0);
    scrolled.refresh(&Backend::Attach(&remote));
    assert!(scrolled.new_messages, "one user row was added");

    let mut unchanged = App::new(&Backend::Attach(&remote));
    unchanged.scroll = Some(0);
    unchanged.refresh(&Backend::Attach(&remote));
    assert!(!unchanged.new_messages, "the user row was already shown");
}

/// A delivered guidance row is replaced only by a user row the refresh added,
/// one row per guidance message.
#[test]
fn a_refresh_resolves_delivered_guidance_once_per_added_user_row() {
    let remote = Remote::offline(vec![user("hello")]);

    let mut shown = App::new(&Backend::Attach(&remote));
    shown.pending_steers = vec![steer(1, "hello", Status::Delivered)];
    shown.refresh(&Backend::Attach(&remote));
    assert_eq!(
        steer_ids(&shown),
        [1],
        "the row was already in the transcript"
    );
    assert!(!shown.delivered_steers.contains(&1));

    let mut added = App::new(&Backend::Attach(&remote));
    added.entries.clear();
    added.pending_steers = vec![
        steer(1, "hello", Status::Delivered),
        steer(2, "hello", Status::Delivered),
    ];
    added.refresh(&Backend::Attach(&remote));
    assert_eq!(steer_ids(&added), [2], "one added row resolves one message");
    assert!(added.delivered_steers.contains(&1));
}

fn recovery_row(input_id: &str, text: &str) -> Entry {
    Entry {
        id: format!("input-{input_id}"),
        input_id: input_id.into(),
        kind: Some(EntryKind::User),
        raw: text.into(),
        input_label: format!("[{input_id}] uncertain"),
        ..Entry::default()
    }
}

fn rows_with_input(app: &App, input_id: &str) -> usize {
    app.entries
        .iter()
        .filter(|entry| entry.input_id == input_id)
        .count()
}

/// Recovery rows stay visible across a same-session refresh, are reconciled by
/// input id, and no other row is carried over from the previous transcript.
#[test]
fn a_refresh_keeps_recovery_rows_by_identity_only() {
    let remote = Remote::offline(vec![user("other prompt")]);
    let mut app = App::new(&Backend::Attach(&remote));
    app.entries.push(recovery_row("in_1", "recover me"));
    app.entries.push(Entry {
        id: "user-9".into(),
        input_id: "in_2".into(),
        kind: Some(EntryKind::User),
        raw: "not a recovery row".into(),
        ..Entry::default()
    });
    app.refresh(&Backend::Attach(&remote));
    let kept: Vec<_> = app
        .entries
        .iter()
        .map(|entry| (entry.raw.as_str(), entry.input_id.as_str()))
        .collect();
    assert_eq!(kept, [("other prompt", ""), ("recover me", "in_1")]);

    let saved = Message {
        id: "in_1".into(),
        input_id: "in_1".into(),
        role: Role::User,
        context_type: otto_controller::DELAYED_PROMPT_CONTEXT_TYPE.into(),
        blocks: vec![Block {
            block_type: BlockType::Text,
            text: "recover me".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let remote = Remote::offline(vec![saved]);
    let mut app = App::new(&Backend::Attach(&remote));
    app.entries = vec![recovery_row("in_1", "recover me")];
    app.refresh(&Backend::Attach(&remote));
    assert_eq!(rows_with_input(&app, "in_1"), 1, "history now holds it");
}

/// The cache-breakdown state is recomputed only when the session changes:
/// a loaded session with usage has an unknown breakdown, one without has none.
#[test]
fn a_refresh_recomputes_the_cache_breakdown_only_for_another_session() {
    let (mut app, remote) = app();
    app.cache_breakdown_complete = Some(true);
    app.refresh(&Backend::Attach(&remote));
    assert_eq!(app.cache_breakdown_complete, Some(true));

    app.info.session_id = "previous-session".into();
    app.refresh(&Backend::Attach(&remote));
    assert_eq!(app.cache_breakdown_complete, None);

    let remote = Remote::offline(vec![assistant_with_usage(Usage {
        input_tokens: 5,
        ..Default::default()
    })]);
    app.cache_breakdown_complete = Some(true);
    app.info.session_id = "previous-session".into();
    app.refresh(&Backend::Attach(&remote));
    assert_eq!(app.cache_breakdown_complete, Some(false));
}

#[test]
fn a_new_app_knows_the_cache_breakdown_only_when_no_tokens_were_reported() {
    for (usage, expected) in [
        (Usage::default(), None),
        (
            Usage {
                input_tokens: 5,
                ..Default::default()
            },
            Some(false),
        ),
        (
            Usage {
                output_tokens: 3,
                ..Default::default()
            },
            Some(false),
        ),
    ] {
        let remote = Remote::offline(vec![assistant_with_usage(usage)]);
        let app = App::new(&Backend::Attach(&remote));
        assert_eq!(app.cache_breakdown_complete, expected, "{usage:?}");
    }
}

/// `refresh_info` takes the backend's info for the same session only.
#[test]
fn refresh_info_applies_only_to_the_same_session() {
    let (mut app, remote) = app();
    app.info.session_name = "stale name".into();
    app.usage.input_tokens = 40;
    app.refresh_info(&Backend::Attach(&remote));
    assert_eq!(app.info, remote.info());
    assert_eq!(app.usage, remote.info().usage);

    app.info.session_id = "previous-session".into();
    app.info.session_name = "kept".into();
    app.refresh_info(&Backend::Attach(&remote));
    assert_eq!(app.info.session_id, "previous-session");
    assert_eq!(app.info.session_name, "kept");
}

#[test]
fn a_system_notice_gets_an_id_from_its_transcript_position() {
    let (mut app, _remote) = app();
    app.push_system("first");
    app.push_system("second");
    let ids: Vec<_> = app.entries.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(ids, ["system-0", "system-1"]);
}

/// A presenter whose failed read can be retried.
struct Retryable;
impl Presenter for Retryable {
    fn key(&self) -> String {
        "retryable".into()
    }
    fn view(&self) -> View {
        View::default()
    }
    fn activate(&mut self, _: Activation) -> Transition {
        Transition::Stay
    }
    fn receive(&mut self, _: Reply) -> Transition {
        Transition::Stay
    }
    fn start(&mut self) -> Option<Request> {
        None
    }
    fn retry(&self) -> Option<Request> {
        Some(Request::Sessions)
    }
}

fn retry_action(app: &App) -> Vec<SurfaceAction> {
    let view = app.active_view().unwrap();
    assert_eq!(view.error.as_deref(), Some("read failed"));
    assert!(!view.loading);
    view.actions
}

/// A failed surface offers Retry, disabled while the outcome of the failed
/// operation is unknown.
#[test]
fn a_failed_surface_offers_retry_enabled_only_when_connected_and_settled() {
    let (mut app, _remote) = app();
    app.transition(0, Transition::Push(Box::new(Retryable)));
    app.surfaces.top_mut().unwrap().state.error = Some("read failed".into());
    let retry = |enabled: bool, reason: Option<&str>| SurfaceAction {
        id: "otto:retry".into(),
        label: "Retry".into(),
        enabled,
        reason: reason.map(str::to_owned),
        shortcut: None,
    };
    assert_eq!(retry_action(&app), [retry(true, None)]);

    app.surfaces.top_mut().unwrap().state.pending = true;
    assert_eq!(
        retry_action(&app),
        [retry(false, Some("operation outcome unknown"))]
    );

    app.surfaces.top_mut().unwrap().state.pending = false;
    app.connected = false;
    assert_eq!(retry_action(&app), [retry(false, None)]);
}
