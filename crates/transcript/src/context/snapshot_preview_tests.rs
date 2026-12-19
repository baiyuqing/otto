//! Tests for persisted timestamps, the display snapshot and the preview text.

use super::*;
use crate::session_types::CompactionMetadata;
use chrono::NaiveDate;

fn utc(year: i32, nanos: u32) -> DateTime<Utc> {
    NaiveDate::from_ymd_opt(year, 8, 27)
        .expect("valid date")
        .and_hms_nano_opt(12, 0, 0, nanos)
        .expect("valid time")
        .and_utc()
}

// Go's time.RFC3339Nano layout is "2006-01-02T15:04:05.999999999Z07:00": the
// fraction is written only when nonzero and its trailing zeros are removed.
#[test]
fn rfc3339_nano_trims_trailing_fraction_zeros_like_go() {
    assert_eq!(format_rfc3339_nano(utc(2026, 0)), "2026-08-27T12:00:00Z");
    assert_eq!(
        format_rfc3339_nano(utc(2026, 500_000_000)),
        "2026-08-27T12:00:00.5Z"
    );
    assert_eq!(
        format_rfc3339_nano(utc(2026, 1_000)),
        "2026-08-27T12:00:00.000001Z"
    );
    assert_eq!(
        format_rfc3339_nano(utc(2026, 123_456_789)),
        "2026-08-27T12:00:00.123456789Z"
    );
    assert_eq!(
        parse_rfc3339("2026-08-27T12:00:00.000001Z"),
        Some(utc(2026, 1_000))
    );
}

#[test]
fn persisted_timestamp_rejects_zero_and_unparseable_years() {
    assert_eq!(
        format_persisted_timestamp(utc(2026, 120_000_000), "message"),
        Ok("2026-08-27T12:00:00.12Z".to_owned())
    );
    assert_eq!(
        format_persisted_timestamp(zero_time(), "message"),
        Err(PiError::invalid("message timestamp is required"))
    );
    // chrono writes year 10000 as "+10000-...", which RFC 3339 cannot parse.
    assert_eq!(
        format_persisted_timestamp(utc(10_000, 0), "context message"),
        Err(PiError::invalid(
            "context message timestamp is outside the RFC3339Nano range"
        ))
    );
}

fn message(id: &str, role: Role, text: &str, input_tokens: Option<i64>) -> Message {
    Message {
        id: id.into(),
        role,
        blocks: vec![Block::text(text)],
        usage: input_tokens.map(|input_tokens| Usage {
            input_tokens,
            output_tokens: 1,
            ..Usage::default()
        }),
        ..Message::default()
    }
}

fn compaction(first_post_checkpoint_message_id: &str) -> CompactionMetadata {
    CompactionMetadata {
        first_post_checkpoint_message_id: first_post_checkpoint_message_id.into(),
        ..CompactionMetadata::default()
    }
}

fn context_tokens(messages: &[Message], latest: Option<&CompactionMetadata>) -> (i64, bool, bool) {
    let snapshot = snapshot_from_state(Usage::default(), false, messages, latest);
    (
        snapshot.context_input_tokens,
        snapshot.context_input_tokens_present,
        snapshot.context_input_tokens_pending,
    )
}

#[test]
fn context_tokens_come_from_the_latest_assistant_after_the_checkpoint() {
    let messages = vec![
        message("a1", Role::Assistant, "before", Some(100)),
        message("u2", Role::User, "after", None),
    ];
    assert_eq!(context_tokens(&messages, None), (100, true, false));
    // The checkpoint starts at u2; a1 is before it, so the count is pending
    // until an assistant message after the checkpoint reports usage.
    assert_eq!(
        context_tokens(&messages, Some(&compaction("u2"))),
        (0, false, true)
    );
    assert_eq!(
        context_tokens(&messages, Some(&compaction("a1"))),
        (100, true, false)
    );
    assert_eq!(
        context_tokens(&messages, Some(&compaction("missing"))),
        (0, false, true)
    );
    assert_eq!(
        context_tokens(&messages, Some(&compaction(""))),
        (0, false, true)
    );
}

#[test]
fn context_tokens_are_absent_when_the_latest_assistant_reports_zero_input() {
    let messages = vec![
        message("a1", Role::Assistant, "older", Some(100)),
        message("a2", Role::Assistant, "latest", Some(0)),
    ];
    assert_eq!(context_tokens(&messages, None), (0, false, false));
    assert_eq!(context_tokens(&[], None), (0, false, false));
}

#[test]
fn last_user_text_is_the_most_recent_user_message() {
    let messages = vec![
        message("u1", Role::User, "first", None),
        message("u2", Role::User, "second", None),
        message("a3", Role::Assistant, "reply", None),
    ];
    assert_eq!(last_user_text(&messages), "second");
    assert_eq!(last_user_text(&messages[2..]), "");
}

#[test]
fn preview_counts_each_collapsed_space_as_one_unit() {
    assert_eq!(preview_text("  a \n\t b  "), "a b");
    assert_eq!(preview_text(" \n "), "");
    // 60 letters and 59 single spaces use 119 units; the next space and
    // letter need 2 more, which exceeds 120.
    let expected = format!("{}...", vec!["a"; 60].join(" "));
    assert_eq!(preview_text(&"a ".repeat(100)), expected);
    let exact = "b".repeat(120);
    assert_eq!(preview_text(&exact), exact);
    assert_eq!(preview_text(&format!("{exact}b")), format!("{exact}..."));
}

// Go's %q-style escape writes C0 and C1 controls (all below U+0100) as
// "\xNN", four display units each.
#[test]
fn preview_escapes_go_control_characters_as_four_units() {
    assert_eq!(preview_text("a\u{1}b\u{7f}\u{9f}"), "a\\x01b\\x7f\\x9f");
    assert_eq!(preview_text("\u{0}"), "\\x00");
    assert_eq!(preview_text("\u{a0}x\u{2028}y"), "x y");
    assert_eq!(preview_text("\u{a1}"), "\u{a1}");
    let thirty = "\u{1}".repeat(30);
    assert_eq!(preview_text(&thirty), "\\x01".repeat(30));
    assert_eq!(
        preview_text(&format!("{thirty}\u{1}")),
        format!("{}...", "\\x01".repeat(30))
    );
}
