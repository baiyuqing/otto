//! Byte, count and path bounds of `Store::recall`, citation sources and the
//! local compaction revision. Each source is charged its text bytes plus one
//! separator byte per text part (`text_bytes`); a source of at most
//! `MAX_SOURCE_BYTES` (16 KiB) is admitted, and one scan charges at most
//! `MAX_SCAN_BYTES` (512 KiB).

use super::*;
use crate::recall::{MAX_QUERY_BYTES, MAX_READ_REFS, Query, RecallResult};
use otto_redact::redactor::Redactor;
use otto_transcript::recall::{Claim, ClaimKind, Completeness, SourceRef};
use otto_transcript::{PiEntry, Session};

const SOURCE_LIMIT: usize = 16 * 1024;
const SCAN_LIMIT: usize = 512 * 1024;

/// User text whose single part is charged exactly `charged` bytes: the text
/// is `charged - 1` bytes long, starting with `marker`.
fn charged_text(marker: &str, charged: usize) -> String {
    let mut text = marker.to_owned();
    text.push_str(&"x".repeat(charged - 1 - marker.len()));
    text
}

fn raw_user(id: &str, parent: Option<&str>, message: serde_json::Value) -> PiEntry {
    let raw = serde_json::json!({
        "type": "message",
        "id": id,
        "parentId": parent,
        "timestamp": "2026-01-01T00:00:00Z",
        "message": message,
    });
    otto_transcript::decode_pi_entry(raw.to_string().as_bytes()).unwrap()
}

fn user_body(text: &str) -> serde_json::Value {
    serde_json::json!({"role": "user", "content": text, "timestamp": 1})
}

fn assert_unavailable(result: &RecallResult) {
    assert!(result.limited);
    assert!(result.items.is_empty());
}

fn session_ref(store: &Store, id: &str) -> SourceRef {
    SourceRef::for_entry(&store.header().id, id)
}

#[test]
fn a_source_of_exactly_the_source_limit_is_searchable_and_readable_and_one_byte_more_is_not() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store
        .append_message(&user(&charged_text("fits-limit ", SOURCE_LIMIT)))
        .unwrap();
    store
        .append_message(&user(&charged_text("over-limit ", SOURCE_LIMIT + 1)))
        .unwrap();
    let path = store.path();
    let fits = session_ref(&store, &message_entry_id(&path, 1));
    let over = session_ref(&store, &message_entry_id(&path, 2));
    let redactor = Redactor::new(&[]);

    // Every search also meets the oversized source, so each one is limited.
    let hits = store.recall(Query::Search("fits-limit"), &redactor);
    assert!(hits.limited);
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].source, fits);

    // The oversized source is skipped and marks the search as limited.
    let hits = store.recall(Query::Search("over-limit"), &redactor);
    assert!(hits.limited);
    assert!(hits.items.is_empty());

    let read = store.recall(Query::Read(std::slice::from_ref(&fits)), &redactor);
    assert_eq!(read.items.len(), 1);
    assert!(read.items[0].text.starts_with("fits-limit "));
    let read = store.recall(Query::Read(std::slice::from_ref(&over)), &redactor);
    assert!(read.items.is_empty() && !read.limited);

    let ids = [1, 2].map(|index| message_entry_id(&path, index));
    let citations = store
        .citation_sources(&ids, &[fits.clone(), over], &redactor)
        .unwrap();
    assert_eq!(citations.fresh.len(), 1);
    assert_eq!(citations.fresh.get(&ids[0]), Some(&fits));
    assert_eq!(citations.inherited.len(), 1);
    assert!(citations.inherited.contains(&fits));
}

#[test]
fn a_source_above_the_old_small_limit_is_searchable() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store
        .append_message(&user(&charged_text("medium-source ", 4000)))
        .unwrap();
    let hits = store.recall(Query::Search("medium-source"), &Redactor::new(&[]));
    assert!(!hits.limited);
    assert_eq!(hits.items.len(), 1);
}

/// Appends `count` user messages charged `SOURCE_LIMIT` bytes each, the first
/// one starting with `oldest-marker`, and returns their entry ids.
fn fill_scan_budget(store: &Store, count: usize) -> Vec<String> {
    for index in 0..count {
        let marker = if index == 0 {
            "oldest-marker "
        } else {
            "filler "
        };
        store
            .append_message(&user(&charged_text(marker, SOURCE_LIMIT)))
            .unwrap();
    }
    let path = store.path();
    (1..=count)
        .map(|index| message_entry_id(&path, index))
        .collect()
}

#[test]
fn search_scans_exactly_the_scan_budget_and_stops_at_the_next_source() {
    let count = SCAN_LIMIT / SOURCE_LIMIT;
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let ids = fill_scan_budget(&store, count);
    let redactor = Redactor::new(&[]);
    // Newest first: the oldest source is charged last and fits exactly.
    let hits = store.recall(Query::Search("oldest-marker"), &redactor);
    assert!(!hits.limited);
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].source, session_ref(&store, &ids[0]));

    // One more newer source pushes the oldest one past the budget.
    store
        .append_message(&user(&charged_text("filler ", SOURCE_LIMIT)))
        .unwrap();
    let hits = store.recall(Query::Search("oldest-marker"), &redactor);
    assert!(hits.limited);
    assert!(hits.items.is_empty());
}

#[test]
fn citation_sources_admit_exactly_the_scan_budget_and_skip_oversized_sources_without_charging_them()
{
    let count = SCAN_LIMIT / SOURCE_LIMIT;
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let ids = fill_scan_budget(&store, count);
    // The newest source is over the source limit. It is skipped before it is
    // charged, so all `count` older sources still fit in the scan budget.
    store
        .append_message(&user(&charged_text("oversized ", SOURCE_LIMIT + 1)))
        .unwrap();
    let redactor = Redactor::new(&[]);
    let citations = store.citation_sources(&ids, &[], &redactor).unwrap();
    assert_eq!(citations.fresh.len(), count);
    assert_eq!(
        citations.fresh.get(&ids[0]),
        Some(&session_ref(&store, &ids[0]))
    );

    store
        .append_message(&user(&charged_text("filler ", SOURCE_LIMIT)))
        .unwrap();
    let newest = message_entry_id(&store.path(), count + 2);
    let mut all = ids.clone();
    all.push(newest.clone());
    let citations = store.citation_sources(&all, &[], &redactor).unwrap();
    assert_eq!(citations.fresh.len(), count);
    assert!(citations.fresh.contains_key(&newest));
    assert!(!citations.fresh.contains_key(&ids[0]));
}

#[test]
fn citation_sources_keep_fresh_ids_and_inherited_refs_separate() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    for text in ["fresh source", "inherited source", "unselected source"] {
        store.append_message(&user(text)).unwrap();
    }
    let path = store.path();
    let [fresh, inherited, unselected] = [1, 2, 3].map(|index| message_entry_id(&path, index));
    let inherited_ref = session_ref(&store, &inherited);
    let citations = store
        .citation_sources(
            std::slice::from_ref(&fresh),
            std::slice::from_ref(&inherited_ref),
            &Redactor::new(&[]),
        )
        .unwrap();
    assert_eq!(citations.fresh.len(), 1);
    assert_eq!(
        citations.fresh.get(&fresh),
        Some(&session_ref(&store, &fresh))
    );
    assert_eq!(citations.inherited.len(), 1);
    assert!(citations.inherited.contains(&inherited_ref));
    assert!(!citations.fresh.contains_key(&unselected));
}

#[test]
fn search_returns_at_most_six_items_and_reports_the_rest_as_limited() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    for index in 0..7 {
        store
            .append_message(&user(&format!("repeated-hit {index}")))
            .unwrap();
    }
    let hits = store.recall(Query::Search("repeated-hit"), &Redactor::new(&[]));
    assert!(hits.limited);
    assert_eq!(hits.items.len(), 6);
    // Newest first: the oldest match ("repeated-hit 0") is left out.
    assert_eq!(hits.items[0].text, "repeated-hit 6");
    assert_eq!(hits.items[5].text, "repeated-hit 1");
}

#[test]
fn search_excerpt_starts_96_bytes_before_the_match_and_spans_512_bytes() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let mut text = "a".repeat(1000);
    text.push_str("NEEDLE");
    text.push_str(&"b".repeat(1000));
    store.append_message(&user(&text)).unwrap();
    let hits = store.recall(Query::Search("needle"), &Redactor::new(&[]));
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].text, &text[1000 - 96..1000 - 96 + 512]);
    assert!(matches!(hits.items[0].completeness, Completeness::Preview));
}

#[test]
fn read_marks_an_excerpt_shorter_than_the_source_as_truncated() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let text = format!("long-read {}", "y".repeat(2000));
    store.append_message(&user(&text)).unwrap();
    store.append_message(&user(&text)).unwrap();
    let path = store.path();
    let refs = [1, 2].map(|index| session_ref(&store, &message_entry_id(&path, index)));
    let read = store.recall(Query::Read(&refs), &Redactor::new(&[]));
    // Each read excerpt is at most 768 bytes. Two of them stay within the
    // 4096-byte response budget, so the second is as long as the first.
    assert_eq!(read.items.len(), 2);
    for item in &read.items {
        assert_eq!(item.text, &text[..768]);
        assert!(matches!(item.completeness, Completeness::Truncated));
    }
}

#[test]
fn a_message_recorded_as_truncated_reads_as_truncated_and_searches_as_preview() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    {
        let mut state = store.lock().unwrap();
        let mut body = user_body("short truncated-record");
        body["truncated"] = serde_json::json!(true);
        state.entries = vec![raw_user("b0000001", None, body)];
        state.leaf_id = Some("b0000001".into());
    }
    let redactor = Redactor::new(&[]);
    let source = session_ref(&store, "b0000001");
    let read = store.recall(Query::Read(&[source]), &redactor);
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].text, "short truncated-record");
    assert!(matches!(
        read.items[0].completeness,
        Completeness::Truncated
    ));
    let hits = store.recall(Query::Search("truncated-record"), &redactor);
    assert_eq!(hits.items.len(), 1);
    assert!(matches!(hits.items[0].completeness, Completeness::Preview));
}

#[test]
fn search_rejects_a_blank_or_oversized_query_and_accepts_one_of_exactly_the_limit() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let exact = "q".repeat(MAX_QUERY_BYTES);
    store
        .append_message(&user(&format!("{exact}q {}", " ".repeat(4))))
        .unwrap();
    let redactor = Redactor::new(&[]);
    assert_unavailable(&store.recall(Query::Search("   "), &redactor));
    assert_unavailable(&store.recall(Query::Search(""), &redactor));
    let over = "q".repeat(MAX_QUERY_BYTES + 1);
    assert_unavailable(&store.recall(Query::Search(&over), &redactor));
    let hits = store.recall(Query::Search(&exact), &redactor);
    assert!(!hits.limited);
    assert_eq!(hits.items.len(), 1);
}

#[test]
fn read_accepts_up_to_four_refs_and_rejects_five() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    for index in 0..=MAX_READ_REFS {
        store
            .append_message(&user(&format!("read-ref {index}")))
            .unwrap();
    }
    let path = store.path();
    let refs: Vec<_> = (1..=MAX_READ_REFS + 1)
        .map(|index| session_ref(&store, &message_entry_id(&path, index)))
        .collect();
    let redactor = Redactor::new(&[]);
    let read = store.recall(Query::Read(&refs[..MAX_READ_REFS]), &redactor);
    assert!(!read.limited);
    assert_eq!(read.items.len(), MAX_READ_REFS);
    assert_unavailable(&store.recall(Query::Read(&refs), &redactor));
}

#[test]
fn a_closed_store_has_no_recallable_history() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("closed-history")).unwrap();
    let source = session_ref(&store, &message_entry_id(&store.path(), 1));
    store.close().unwrap();
    let redactor = Redactor::new(&[]);
    assert_unavailable(&store.recall(Query::Search("closed-history"), &redactor));
    assert_unavailable(&store.recall(Query::Read(&[source]), &redactor));
}

/// Replaces the store's entries with a chain of `length` user messages and
/// returns the id of the root entry, which holds `root-marker`.
fn install_chain(store: &Store, length: usize) -> String {
    let mut state = store.lock().unwrap();
    let id = |index: usize| format!("c{index:07x}");
    state.entries = (0..length)
        .map(|index| {
            let parent = index.checked_sub(1).map(id);
            let text = if index == 0 { "root-marker" } else { "link" };
            raw_user(&id(index), parent.as_deref(), user_body(text))
        })
        .collect();
    state.leaf_id = Some(id(length - 1));
    id(0)
}

#[test]
fn an_active_path_of_8192_entries_is_recallable_and_8193_is_not() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let redactor = Redactor::new(&[]);
    let root = install_chain(&store, 8192);
    let hits = store.recall(Query::Search("root-marker"), &redactor);
    assert!(!hits.limited);
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].source, session_ref(&store, &root));

    install_chain(&store, 8193);
    assert_unavailable(&store.recall(Query::Search("root-marker"), &redactor));
}

#[test]
fn the_local_compaction_revision_skips_trailing_provider_call_records_only() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("revision source")).unwrap();
    let message = message_entry_id(&store.path(), 1);
    assert_eq!(store.local_compaction_revision(), Some(message.clone()));

    store
        .append_custom_entry(otto_transcript::PROVIDER_CALL_CUSTOM_TYPE, "{}")
        .unwrap();
    assert_eq!(store.local_compaction_revision(), Some(message));

    store.append_custom_entry("test.other", "{}").unwrap();
    let leaf = store.lock().unwrap().leaf_id.clone();
    assert!(leaf.is_some());
    assert_eq!(store.local_compaction_revision(), leaf);
}

#[test]
fn a_local_compaction_whose_claim_cites_an_unknown_source_is_rejected() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("claim source")).unwrap();
    store.append_message(&user("kept")).unwrap();
    let kept = message_entry_id(&store.path(), 2);
    let mut checkpoint = checkpoint(&kept);
    checkpoint.details.claims.push(Claim {
        text: "unsupported".into(),
        scope: "test".into(),
        kind: ClaimKind::UserStatement,
        refs: vec![session_ref(&store, "deadbeef")],
        supersedes: vec![],
    });
    let revision = store.local_compaction_revision().unwrap();
    let error = store
        .append_compaction_at(&checkpoint, Some(&revision))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("local compaction claim source is unavailable"),
        "{error}"
    );
    assert!(store.latest_compaction().is_none());
}
