//! When the estimate covers the whole request, which usage reports may anchor
//! it, and how additions treat non-positive deltas.

use super::*;
use otto_core::model::{Role, Usage};
use otto_core::remote_compaction::RemoteCompaction;

fn message(id: &str, role: Role, input_tokens: Option<i64>) -> Message {
    Message {
        id: id.to_owned(),
        role,
        blocks: vec![Block::text("fixture text")],
        usage: input_tokens.map(|input_tokens| Usage {
            input_tokens,
            output_tokens: 7,
            ..Default::default()
        }),
        ..Message::default()
    }
}

fn request(remote: bool, messages: Vec<Message>) -> Request {
    Request {
        system_prompt: "system".into(),
        messages,
        remote_compaction: remote.then(|| RemoteCompaction {
            provider: "chatgpt".into(),
            id: "cmp_fixture".into(),
            encrypted_content: "opaque".into(),
        }),
        ..Request::default()
    }
}

#[test]
fn a_request_without_an_opaque_remote_prefix_is_complete() {
    assert!(estimate_complete(&request(false, Vec::new())));
    assert!(estimate_complete(&request(
        false,
        vec![message("u", Role::User, None)]
    )));
}

#[test]
fn an_opaque_remote_prefix_is_complete_only_after_an_assistant_reports_input_usage() {
    assert!(!estimate_complete(&request(true, Vec::new())));
    assert!(!estimate_complete(&request(
        true,
        vec![message("a", Role::Assistant, None)]
    )));
    assert!(!estimate_complete(&request(
        true,
        vec![message("a", Role::Assistant, Some(0))]
    )));
    assert!(!estimate_complete(&request(
        true,
        vec![message("u", Role::User, Some(40))]
    )));
    assert!(estimate_complete(&request(
        true,
        vec![
            message("u", Role::User, None),
            message("a", Role::Assistant, Some(1)),
        ]
    )));
}

#[test]
fn a_zero_input_usage_report_does_not_anchor_the_estimate() {
    let request = request(
        false,
        vec![
            message("u", Role::User, None),
            message("a", Role::Assistant, Some(0)),
        ],
    );
    assert_eq!(
        estimate_request(&request, None),
        estimate_unanchored_request(&request)
    );
    assert_eq!(
        estimate_unanchored_request(&request),
        3 + estimate_string("system")
            + estimate_message(&request.messages[0])
            + estimate_message(&request.messages[1])
    );
}

#[test]
fn non_positive_deltas_leave_the_total_unchanged() {
    assert_eq!(saturating_add(10, -4), 10);
    assert_eq!(saturating_add(10, 0), 10);
    assert_eq!(saturating_add(10, 5), 15);
    assert_eq!(saturating_add(i64::MAX - 1, 5), i64::MAX);
    assert_eq!(saturating_add(i64::MAX, -4), i64::MAX);
}
