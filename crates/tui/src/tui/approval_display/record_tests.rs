//! The unabridged approval record shown in the approval panel, and the
//! transcript projection that keeps one entry per approval ID.
use super::{full_record, retain, upsert};
use crate::tui::entries::{Entry, EntryKind};
use otto_core::approval::{
    ApplicationState, Authority, Choice, Kind, Request, ReviewAssessment, ReviewMetadata,
    ReviewOutcome, ReviewStatus, RiskLevel, Scope, State, Subject, UserAuthorization,
};

fn request() -> Request {
    Request {
        options: vec![],
        schema_version: 1,
        id: "approval-7".into(),
        revision: 3,
        kind: Kind::Authorization,
        authority: Authority::Boundary,
        scope: Scope {
            workspace: "/work".into(),
            session_id: "session".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: "call-1".into(),
            source: "bash".into(),
            id: "bash".into(),
            version: "1".into(),
            details: String::new(),
        },
        title: "Run command".into(),
        reason: "requested by the user".into(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: State::Pending,
        decision: None,
        application: ApplicationState::NotRequired,
        application_error: String::new(),
        review: None,
    }
}

/// The value printed under `label` in a record: the indented line after `label:`.
fn value_of(record: &str, label: &str) -> Option<String> {
    let mut lines = record.lines();
    lines.find(|line| *line == format!("{label}:"))?;
    lines.next().map(|line| line.trim_start().to_string())
}

#[test]
fn full_record_lists_every_field_and_decodes_nested_json_details_by_depth() {
    let mut request = request();
    request.options = vec![
        Choice {
            id: "once".into(),
            label: "Allow once".into(),
            scope: "this command only".into(),
        },
        Choice {
            id: "deny".into(),
            label: "Deny".into(),
            scope: "the command does not run".into(),
        },
    ];
    // Keys are in alphabetical order, so the expected order does not depend on
    // whether serde_json keeps insertion order.
    request.subject.details =
        r#"{"args":["-l","/work"],"command":"ls","empty_list":[],"empty_map":{},"skipped":""}"#
            .into();
    let expected = [
        "Approval:",
        "  Run command",
        "ID:",
        "  approval-7",
        "State:",
        "  pending",
        "Operation:",
        "  bash",
        "Reason:",
        "  requested by the user",
        "Decision — Allow once:",
        "  this command only",
        "Decision — Deny:",
        "  the command does not run",
        "Authorization:",
        "  once",
        "Application:",
        "  not required",
        "Request details:",
        "  args:",
        "    [0]:",
        "      -l",
        "    [1]:",
        "      /work",
        "  command:",
        "    ls",
        "  empty_list:",
        "    []",
        "  empty_map:",
        "    {}",
    ]
    .join("\n");
    assert_eq!(full_record(&request), expected);
}

#[test]
fn full_record_decodes_a_top_level_array_and_empty_containers_literally() {
    let mut request = request();
    request.subject.details = r#"[["a"],{}]"#.into();
    let record = full_record(&request);
    let details = record
        .split_once("Request details:\n")
        .map(|(_, details)| details)
        .unwrap();
    assert_eq!(details, "  [0]:\n    [0]:\n      a\n  [1]:\n    {}");
    request.subject.details = "{}".into();
    assert!(full_record(&request).ends_with("Request details:\n  {}"));
    request.subject.details = "[]".into();
    assert!(full_record(&request).ends_with("Request details:\n  []"));
}

#[test]
fn full_record_state_separates_human_pending_from_automatic_review() {
    let mut request = request();
    assert_eq!(
        value_of(&full_record(&request), "State").as_deref(),
        Some("pending")
    );

    request.review = Some(ReviewMetadata {
        status: ReviewStatus::HumanRequired,
        assessment: None,
        settings_revision: 1,
        evidence_digest: "evidence".into(),
        policy_digest: "policy".into(),
    });
    assert_eq!(
        value_of(&full_record(&request), "State").as_deref(),
        Some("pending")
    );

    let review = request.review.as_mut().unwrap();
    review.status = ReviewStatus::Reviewing;
    review.assessment = Some(ReviewAssessment {
        risk: RiskLevel::Low,
        user_authorization: UserAuthorization::Unknown,
        outcome: ReviewOutcome::Ask,
        reason: "The reviewer has not finished.".into(),
    });
    let record = full_record(&request);
    assert_eq!(value_of(&record, "State").as_deref(), Some("reviewing"));
    assert!(record.starts_with("Review reason:\n  The reviewer has not finished.\nApproval:\n"));

    request.state = State::Approved;
    assert_eq!(
        value_of(&full_record(&request), "State").as_deref(),
        Some("approved")
    );
}

#[test]
fn full_record_authorization_names_confirmation_persistent_and_once() {
    let mut request = request();
    assert_eq!(
        value_of(&full_record(&request), "Authorization").as_deref(),
        Some("once")
    );
    request.persistent = true;
    assert_eq!(
        value_of(&full_record(&request), "Authorization").as_deref(),
        Some("persistent")
    );
    request.kind = Kind::Confirmation;
    assert_eq!(
        value_of(&full_record(&request), "Authorization").as_deref(),
        Some("proposal confirmation")
    );
    request.persistent = false;
    assert_eq!(
        value_of(&full_record(&request), "Authorization").as_deref(),
        Some("proposal confirmation")
    );
}

#[test]
fn upsert_adds_one_system_entry_keyed_by_the_approval_id() {
    let mut entries = Vec::new();
    let request = request();
    upsert(&mut entries, &request);
    assert_eq!(
        entries,
        vec![Entry {
            id: "approval:approval-7".into(),
            kind: Some(EntryKind::System),
            approval: Some(request),
            ..Entry::default()
        }]
    );
}

#[test]
fn upsert_replaces_on_an_equal_or_newer_revision_and_ignores_an_older_one() {
    let mut entries = Vec::new();
    let mut request = request();
    upsert(&mut entries, &request);

    // The same revision delivered again replaces the stored copy.
    request.application = ApplicationState::Applied;
    upsert(&mut entries, &request);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].approval.as_ref(), Some(&request));

    let mut newer = request.clone();
    newer.revision = 4;
    newer.state = State::Approved;
    upsert(&mut entries, &newer);
    assert_eq!(entries[0].approval.as_ref(), Some(&newer));

    let mut older = newer.clone();
    older.revision = 3;
    older.state = State::Pending;
    upsert(&mut entries, &older);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].approval.as_ref(), Some(&newer));
}

fn user(id: &str, raw: &str) -> Entry {
    Entry {
        id: id.into(),
        kind: Some(EntryKind::User),
        raw: raw.into(),
        ..Entry::default()
    }
}

#[test]
fn retain_anchors_an_approval_to_the_neighbor_with_the_same_id_before_text_matches() {
    let mut approval = Vec::new();
    upsert(&mut approval, &request());
    let previous = vec![user("message-2", "yes"), approval[0].clone()];
    // The reloaded history has an earlier row with identical text; the
    // approval stays after the row whose ID matches.
    let mut entries = vec![user("message-1", "yes"), user("message-2", "yes")];
    retain(&mut entries, &previous);
    let order: Vec<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(order, ["message-1", "message-2", "approval:approval-7"]);
}
