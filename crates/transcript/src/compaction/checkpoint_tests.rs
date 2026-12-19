//! Compaction tests: detail caps at their exact limits, path cleaning of
//! multi-byte elements, checkpoint boundary resolution, and the first
//! message after a checkpoint.

use super::*;
use crate::codec::decode_pi_entry;
use crate::recall::{Claim, ClaimKind, MAX_CLAIMS, SourceRef};
use serde_json::json;

const TIMESTAMP: &str = "2026-08-27T12:00:00Z";

fn decode(line: serde_json::Value) -> PiEntry {
    decode_pi_entry(line.to_string().as_bytes()).expect("entry decodes")
}

fn user(id: &str, parent_id: Option<&str>) -> PiEntry {
    decode(json!({
        "type": "message", "id": id, "parentId": parent_id, "timestamp": TIMESTAMP,
        "message": {"role": "user", "content": format!("text {id}"), "timestamp": 1},
    }))
}

fn other_custom(id: &str, parent_id: &str) -> PiEntry {
    decode(json!({
        "type": "custom", "id": id, "parentId": parent_id, "timestamp": TIMESTAMP,
        "customType": "example.other", "data": {},
    }))
}

fn checkpoint(id: &str, parent_id: &str, first_kept: Option<&str>, tail: bool) -> PiEntry {
    let mut line = json!({
        "type": "compaction", "id": id, "parentId": parent_id, "timestamp": TIMESTAMP,
        "summary": "summary", "tokensBefore": 10,
    });
    if let Some(first_kept) = first_kept {
        line["firstKeptEntryId"] = json!(first_kept);
    }
    if tail {
        line["retainedTail"] = json!([{"role": "user", "content": "kept", "timestamp": 1}]);
    }
    decode(line)
}

fn claim(text: &str) -> Claim {
    Claim {
        text: text.into(),
        scope: "repository".into(),
        kind: ClaimKind::Inference,
        refs: vec![SourceRef::for_entry("session", "0000000a")],
        supersedes: Vec::new(),
    }
}

fn short_paths(prefix: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("{prefix}{index:05}"))
        .collect()
}

#[test]
fn detail_path_bytes_are_summed_across_paths() {
    let mut details = CompactionDetails {
        read_files: vec!["a".repeat(40_000)],
        modified_files: vec!["b".repeat(COMPACTION_DETAILS_MAXIMUM_BYTES - 40_000)],
        ..CompactionDetails::default()
    };
    validate_compaction_details(&details).expect("paths that sum to the limit are accepted");
    details.modified_files[0].push('b');
    let error = validate_compaction_details(&details).expect_err("one byte over the limit");
    assert_eq!(error.kind(), PiErrorKind::EntryTooLarge);
}

#[test]
fn claim_details_are_bounded_in_count_and_shape() {
    let mut details = CompactionDetails {
        claims: (0..MAX_CLAIMS)
            .map(|index| claim(&format!("claim {index}")))
            .collect(),
        ..CompactionDetails::default()
    };
    validate_compaction_details(&details).expect("the maximum claim count is accepted");
    details.claims.push(claim("one more"));
    let error = validate_compaction_details(&details).expect_err("one claim over the limit");
    assert!(
        error
            .to_string()
            .ends_with("invalid local compaction claim details")
    );

    let malformed = CompactionDetails {
        claims: vec![claim("fine"), claim("  ")],
        ..CompactionDetails::default()
    };
    let error = validate_compaction_details(&malformed).expect_err("blank claim text");
    assert_eq!(error.kind(), PiErrorKind::Invalid);
}

#[test]
fn memory_reference_lists_accept_exactly_the_maximum_count() {
    let records: Vec<MemoryRecordRef> = (0..MEMORY_RECALL_MAXIMUM_RECORDS)
        .map(|index| MemoryRecordRef {
            id: format!("rec-{index:05}"),
            revision: None,
        })
        .collect();
    let details = CompactionDetails {
        memory_records: records.clone(),
        memory_retracted: records,
        ..CompactionDetails::default()
    };
    validate_compaction_details(&details).expect("the maximum reference count is accepted");
}

#[test]
fn clean_path_keeps_dot_prefixed_names_and_drops_whole_elements_for_dot_dot() {
    for (input, want) in [
        (".hidden", ".hidden"),
        ("a/.b", "a/.b"),
        ("..a", "..a"),
        ("a/..b", "a/..b"),
        ("abc/..", "."),
        ("abc/../d", "d"),
        ("/abc/..", "/"),
    ] {
        assert_eq!(clean_path(input), want, "{input}");
    }
    assert!(valid_compaction_detail_path(".gitignore"));
    assert!(valid_compaction_detail_path("src/..rs"));
}

#[test]
fn each_detail_field_alone_makes_details_present() {
    let cases = [
        CompactionDetails {
            read_files: vec!["a.go".into()],
            ..CompactionDetails::default()
        },
        CompactionDetails {
            modified_files: vec!["a.go".into()],
            ..CompactionDetails::default()
        },
        CompactionDetails {
            omitted_read_files: 1,
            ..CompactionDetails::default()
        },
        CompactionDetails {
            omitted_modified_files: 1,
            ..CompactionDetails::default()
        },
        CompactionDetails {
            claims: vec![claim("fact")],
            ..CompactionDetails::default()
        },
    ];
    for details in cases {
        assert!(compaction_details_present(&details), "{details:?}");
    }
}

#[test]
fn real_context_entries_are_messages_branch_summaries_and_custom_messages() {
    for type_name in ["message", "branch_summary", "custom_message"] {
        let entry = PiEntry::new(type_name, "0000000a", None, TIMESTAMP);
        assert!(is_real_compaction_context_entry(&entry), "{type_name}");
    }
    for type_name in [
        "compaction",
        "custom",
        "model_change",
        "context_edit",
        "label",
    ] {
        let entry = PiEntry::new(type_name, "0000000a", None, TIMESTAMP);
        assert!(!is_real_compaction_context_entry(&entry), "{type_name}");
    }
}

/// a, b (first kept), checkpoint c, a non-context custom entry d, then e, f.
fn anchored_session() -> Vec<PiEntry> {
    vec![
        user("0000000a", None),
        user("0000000b", Some("0000000a")),
        checkpoint("0000000c", "0000000b", Some("0000000b"), false),
        other_custom("0000000d", "0000000c"),
        user("0000000e", Some("0000000d")),
        user("0000000f", Some("0000000e")),
    ]
}

#[test]
fn latest_metadata_names_the_first_real_entry_after_the_checkpoint() {
    let entries = anchored_session();
    let metadata = latest_compaction_metadata(&entries, "0000000f")
        .expect("metadata resolves")
        .expect("a checkpoint is on the path");
    assert_eq!(metadata.id, "0000000c");
    assert_eq!(metadata.first_kept_entry_id, "0000000b");
    assert!(!metadata.retained_tail_only);
    assert_eq!(metadata.first_post_checkpoint_message_id, "0000000e");

    let at_checkpoint = latest_compaction_metadata(&entries[..3], "0000000c")
        .expect("metadata resolves")
        .expect("a checkpoint is on the path");
    assert_eq!(at_checkpoint.first_post_checkpoint_message_id, "");
}

#[test]
fn projection_names_the_first_post_checkpoint_entry_that_has_a_message() {
    let entries = anchored_session();
    let mut metadata = latest_compaction_metadata(&entries, "0000000f")
        .expect("metadata resolves")
        .expect("a checkpoint is on the path");
    // Entry b has a projected message too, but it is before the checkpoint.
    let projected = ["0000000b", "0000000f"].map(|id| otto_core::model::Message {
        id: id.into(),
        ..otto_core::model::Message::default()
    });
    project_compaction_metadata(&mut metadata, &entries, "0000000f", &projected)
        .expect("projection resolves");
    assert_eq!(metadata.first_post_checkpoint_message_id, "0000000f");

    project_compaction_metadata(&mut metadata, &entries, "0000000f", &[])
        .expect("projection resolves");
    assert_eq!(metadata.first_post_checkpoint_message_id, "");
}

#[test]
fn a_boundary_resolves_only_to_an_entry_before_the_checkpoint() {
    let root = user("0000000a", None);
    let missing = checkpoint("0000000b", "0000000a", Some("0000000f"), false);
    let error = resolve_compaction_boundary(&[root.clone(), missing], 1)
        .expect_err("an absent first-kept entry is rejected");
    assert!(
        error.to_string().ends_with(
            "compaction firstKeptEntryId is not on the active path before the checkpoint"
        ),
        "{error}"
    );

    let with_tail = checkpoint("0000000b", "0000000a", Some("0000000f"), true);
    assert_eq!(
        resolve_compaction_boundary(&[root.clone(), with_tail], 1).expect("tail fallback"),
        (String::new(), true)
    );

    let anchored = checkpoint("0000000b", "0000000a", Some("0000000a"), true);
    assert_eq!(
        resolve_compaction_boundary(&[root, anchored], 1).expect("anchor on the path"),
        ("0000000a".to_owned(), false)
    );
}

#[test]
fn sanitize_caps_modified_and_read_paths_by_count() {
    let modified = sanitize_compaction_details(&CompactionDetails {
        modified_files: short_paths("m", COMPACTION_DETAILS_MAXIMUM_PATHS + 1),
        ..CompactionDetails::default()
    });
    assert_eq!(
        modified.modified_files,
        short_paths("m", COMPACTION_DETAILS_MAXIMUM_PATHS)
    );
    assert_eq!(modified.omitted_modified_files, 1);

    let mixed = sanitize_compaction_details(&CompactionDetails {
        modified_files: short_paths("m", 1_000),
        read_files: short_paths("r", 30),
        ..CompactionDetails::default()
    });
    assert_eq!(mixed.modified_files.len(), 1_000);
    assert_eq!(mixed.read_files, short_paths("r", 24));
    assert_eq!(mixed.omitted_read_files, 6);
    assert_eq!(mixed.omitted_modified_files, 0);
}

#[test]
fn sanitize_caps_modified_and_read_paths_by_remaining_bytes() {
    let paths = vec!["a".repeat(30_000), "b".repeat(30_000), "c".repeat(10_000)];
    let modified = sanitize_compaction_details(&CompactionDetails {
        modified_files: paths.clone(),
        ..CompactionDetails::default()
    });
    assert_eq!(modified.modified_files, paths[..2]);
    assert_eq!(modified.omitted_modified_files, 1);

    let read = sanitize_compaction_details(&CompactionDetails {
        read_files: paths.clone(),
        ..CompactionDetails::default()
    });
    assert_eq!(read.read_files, paths[..2]);
    assert_eq!(read.omitted_read_files, 1);

    let after_modified = sanitize_compaction_details(&CompactionDetails {
        modified_files: vec!["m".repeat(40_000)],
        read_files: vec!["r".repeat(30_000)],
        ..CompactionDetails::default()
    });
    assert!(after_modified.read_files.is_empty());
    assert_eq!(after_modified.omitted_read_files, 1);

    let exact = vec!["x".repeat(COMPACTION_DETAILS_MAXIMUM_BYTES)];
    let fitted = sanitize_compaction_details(&CompactionDetails {
        read_files: exact.clone(),
        ..CompactionDetails::default()
    });
    assert_eq!(fitted.read_files, exact);
    assert_eq!(fitted.omitted_read_files, 0);
}
