//! Context tests: entry id and entry base validation, root counting, the
//! warning cap, and context edits of `custom_message` entries.

use super::*;
use crate::codec::decode_pi_entry;
use serde_json::json;

const TIMESTAMP: &str = "2026-08-27T12:00:00Z";

fn decode(line: serde_json::Value) -> PiEntry {
    decode_pi_entry(line.to_string().as_bytes()).expect("entry decodes")
}

fn user(id: &str, parent_id: Option<&str>, text: &str) -> PiEntry {
    decode(json!({
        "type": "message", "id": id, "parentId": parent_id, "timestamp": TIMESTAMP,
        "message": {"role": "user", "content": text, "timestamp": 1},
    }))
}

fn messages(warnings: &[Warning]) -> Vec<&str> {
    warnings
        .iter()
        .map(|warning| warning.message.as_str())
        .collect()
}

#[test]
fn pi_entry_ids_are_exactly_eight_lowercase_hex_digits() {
    for id in ["0000000a", "deadbeef", "12345678"] {
        assert!(is_pi_entry_id(id), "{id}");
    }
    for id in [
        "",
        "0000000",
        "000000000",
        "0000000A",
        "0000000g",
        " 0000000a",
    ] {
        assert!(!is_pi_entry_id(id), "{id:?}");
    }
}

#[test]
fn index_rejects_an_entry_with_a_malformed_base() {
    let root = PiEntry::new("message", "0000000a", None, TIMESTAMP);
    let cases = [
        (
            PiEntry::new(" ", "0000000b", None, TIMESTAMP),
            "entry type is required",
        ),
        (
            PiEntry::new("message", "0000000B", None, TIMESTAMP),
            "entry id must be eight lowercase hexadecimal characters",
        ),
        (
            PiEntry::new("message", "0000000b", None, "yesterday"),
            "entry timestamp is invalid",
        ),
        (
            PiEntry::new("message", "0000000b", Some("PARENT01".into()), TIMESTAMP),
            "parent id must be eight lowercase hexadecimal characters",
        ),
    ];
    for (bad, want) in cases {
        let error = index_context_entries(&[root.clone(), bad])
            .err()
            .unwrap_or_else(|| panic!("{want}: expected rejection"));
        assert_eq!(error.kind(), PiErrorKind::Invalid, "{want}");
        let text = error.to_string();
        assert!(text.starts_with("session entry 2: "), "{text}");
        assert!(text.ends_with(want), "{text}");
    }
    let (_, warnings) = index_context_entries(&[root]).expect("a well-formed entry is accepted");
    assert!(warnings.is_empty());
}

#[test]
fn index_warns_once_when_the_file_has_more_than_one_root() {
    let root = user("0000000a", None, "one");
    let child = user("0000000b", Some("0000000a"), "two");
    let (_, warnings) = index_context_entries(&[root.clone(), child]).expect("one root");
    assert!(warnings.is_empty());

    let second_root = user("0000000c", None, "three");
    let (_, warnings) = index_context_entries(&[root.clone(), second_root]).expect("two roots");
    assert_eq!(messages(&warnings), ["session contains multiple roots"]);

    let orphan = user("0000000d", Some("0000000f"), "orphan");
    let (_, warnings) = index_context_entries(&[root, orphan]).expect("orphan becomes a root");
    assert_eq!(
        messages(&warnings),
        [
            "session entry 0000000d has missing parent 0000000f; treating entry as a root",
            "session contains multiple roots",
        ]
    );
}

#[test]
fn the_warning_collector_keeps_the_cap_and_marks_the_last_slot_as_omitted() {
    let mut exact = WarningCollector::default();
    for index in 0..MAX_CONTEXT_WARNINGS {
        exact.add(format!("warning {index}"));
    }
    assert_eq!(exact.warnings.len(), MAX_CONTEXT_WARNINGS);
    assert_eq!(
        exact
            .warnings
            .last()
            .map(|warning| warning.message.as_str()),
        Some("warning 31")
    );

    let mut over = WarningCollector::default();
    for index in 0..=MAX_CONTEXT_WARNINGS + 3 {
        over.add(format!("warning {index}"));
    }
    assert_eq!(over.warnings.len(), MAX_CONTEXT_WARNINGS);
    assert_eq!(
        over.warnings[MAX_CONTEXT_WARNINGS - 2].message,
        "warning 30"
    );
    assert_eq!(
        over.warnings[MAX_CONTEXT_WARNINGS - 1].message,
        "additional session warnings omitted"
    );
}

#[test]
fn build_context_caps_warnings_from_unknown_entries() {
    let mut entries = vec![user("0000000a", None, "go")];
    for index in 1..=40u32 {
        let id = format!("1{index:07x}");
        let parent = entries.last().map(|entry| entry.id.clone());
        entries.push(PiEntry::new("future_kind", &id, parent, TIMESTAMP));
    }
    let leaf = entries.last().expect("entries").id.clone();
    let (_, warnings) = build_context(&entries, &leaf).expect("unknown entries are skipped");
    assert_eq!(warnings.len(), MAX_CONTEXT_WARNINGS);
    assert_eq!(
        warnings[0].message,
        "ignored unknown active session entry 10000001 of type future_kind"
    );
    assert_eq!(
        warnings[MAX_CONTEXT_WARNINGS - 1].message,
        "additional session warnings omitted"
    );
}

#[test]
fn a_context_edit_replaces_a_custom_message_in_the_model_projection_only() {
    let root = user("0000000a", None, "go");
    let note = decode(json!({
        "type": "custom_message", "id": "0000000b", "parentId": "0000000a",
        "timestamp": TIMESTAMP, "customType": "task_notification",
        "content": "original note", "display": true,
    }));
    let mut edit = PiEntry::new(
        "context_edit",
        "0000000c",
        Some("0000000b".into()),
        TIMESTAMP,
    );
    edit.context_edit = Some(PiContextEdit {
        target_id: "0000000b".into(),
        replacement: Some(
            serde_json::value::to_raw_value(&json!({"content": "replacement note"}))
                .expect("replacement encodes"),
        ),
        replacement_content: Some(
            serde_json::value::to_raw_value("replacement note").expect("content encodes"),
        ),
        replacement_text: Some("replacement note".into()),
        ..PiContextEdit::default()
    });
    let (resolved, warnings) =
        build_context(&[root, note, edit], "0000000c").expect("edit resolves");
    assert!(warnings.is_empty(), "{warnings:?}");
    let texts = |list: &[Message]| list.iter().map(Message::text).collect::<Vec<_>>();
    assert_eq!(texts(&resolved.messages), ["go", "original note"]);
    assert_eq!(texts(&resolved.model_messages), ["go", "replacement note"]);
}

#[test]
fn an_empty_file_has_an_empty_path_only_for_an_empty_leaf() {
    let (index, _) = index_context_entries(&[]).expect("empty file");
    assert!(
        active_context_path(&[], "", &index)
            .expect("empty leaf")
            .is_empty()
    );
    let error = active_context_path(&[], "0000000a", &index).expect_err("named leaf");
    assert!(
        error.to_string().ends_with("active leaf does not exist"),
        "{error}"
    );
}
