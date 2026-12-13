use super::*;
use crate::recall::Query;
use otto_core::agent::redactor::Redactor;
use otto_core::session::Session;
use otto_core::session::recall::{Claim, ClaimKind, Completeness, SourceRef};

#[test]
fn recall_finds_two_compacted_port_changes_after_restart_even_when_summaries_omit_them() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("生产端口 8443")).unwrap();
    store.append_message(&assistant("Noted.")).unwrap();
    store.append_message(&user("生产端口改为 9443")).unwrap();
    let path = store.path();
    let old = message_entry_id(&path, 1);
    let correction = message_entry_id(&path, 3);
    let old_ref = SourceRef::for_entry(&store.header().id, &old);
    let mut first = checkpoint(&correction);
    first.details.claims.push(Claim {
        text: "Initial production port recorded".into(),
        scope: "production".into(),
        kind: ClaimKind::UserStatement,
        refs: vec![old_ref.clone()],
        supersedes: vec![],
    });
    let rev = store.local_compaction_revision().unwrap();
    store.append_compaction_at(&first, Some(&rev)).unwrap();
    store.append_message(&assistant("Noted change.")).unwrap();
    store
        .append_message(&user("what was the previous value?"))
        .unwrap();
    let mut second = checkpoint(&message_entry_id(&path, 5));
    second.details.claims = first.details.claims;
    assert!(store.append_compaction_at(&second, Some(&rev)).is_err());
    let rev = store.local_compaction_revision().unwrap();
    store.append_compaction_at(&second, Some(&rev)).unwrap();
    store.close().unwrap();
    let (store, _) = Store::open(&path).unwrap();
    assert_eq!(
        store.latest_compaction().unwrap().details.claims,
        second.details.claims
    );
    let redactor = Redactor::new(&[]);
    let results = store.recall(Query::Search("生产端口"), &redactor);
    assert!(!results.limited);
    assert_eq!(results.items.len(), 2);
    assert!(results.items[0].text.contains("9443"));
    assert!(results.items[1].text.contains("8443"));
    assert_eq!(results.items[1].source, old_ref);
    let read = store.recall(Query::Read(&[old_ref]), &redactor);
    assert!(matches!(read.items[0].completeness, Completeness::Complete));
}

#[test]
fn historical_tool_results_are_not_recallable_or_citable() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let calls = [("call-1", "read"), ("call-2", "mcp__private__lookup")];
    store.append_message(&user("visibility user")).unwrap();
    store.append_message(&tool_calls(&calls)).unwrap();
    for (id, name) in calls {
        store
            .append_message(&tool_result(id, name, "visibility tool result"))
            .unwrap();
    }
    store
        .append_message(&assistant("visibility assistant"))
        .unwrap();

    let path = store.path();
    let session = store.header().id;
    let ids = [1, 3, 4, 5].map(|index| message_entry_id(&path, index));
    let [user_ref, builtin_ref, extension_ref, assistant_ref] =
        ids.each_ref().map(|id| SourceRef::for_entry(&session, id));
    let redactor = Redactor::new(&[]);

    let hits = store.recall(Query::Search("visibility"), &redactor);
    assert!(!hits.limited);
    assert_eq!(hits.items.len(), 2);
    assert_eq!(hits.items[0].source, assistant_ref);
    assert_eq!(hits.items[1].source, user_ref);

    let refs = [user_ref, builtin_ref, extension_ref, assistant_ref];
    let read = store.recall(Query::Read(&refs), &redactor);
    assert!(!read.limited);
    assert_eq!(read.items.len(), 2);
    assert_eq!(read.items[0].source, refs[0]);
    assert_eq!(read.items[1].source, refs[3]);

    // Both newly selected message IDs and refs inherited from earlier
    // checkpoints must go through the same visibility policy as recall.
    let citations = store.citation_sources(&ids, &refs, &redactor).unwrap();
    assert_eq!(citations.fresh.len(), 2);
    assert_eq!(citations.fresh.get(&ids[0]), Some(&refs[0]));
    assert_eq!(citations.fresh.get(&ids[3]), Some(&refs[3]));
    assert_eq!(citations.inherited.len(), 2);
    assert!(citations.inherited.contains(&refs[0]));
    assert!(citations.inherited.contains(&refs[3]));
}

#[test]
fn recall_redacts_before_matching_and_hides_siblings_and_context_edit_originals() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    {
        let mut state = store.lock().unwrap();
        let make = |id: &str, parent: Option<&str>, body: &str| {
            let raw = serde_json::json!({
                "type": "message",
                "id": id,
                "parentId": parent,
                "timestamp": "2026-01-01T00:00:00Z",
                "message": {"role": "user", "content": body, "timestamp": 1},
            });
            otto_core::session::decode_pi_entry(raw.to_string().as_bytes()).unwrap()
        };
        state.entries = vec![
            make("a0000001", None, "withdrawn evidence"),
            make("a0000002", Some("a0000001"), "sibling evidence"),
            make(
                "a0000003",
                Some("a0000001"),
                "visible evidence fake-boundary-value",
            ),
            otto_core::session::decode_pi_entry(
                br#"{
                    "type": "context_edit",
                    "id": "a0000004",
                    "parentId": "a0000003",
                    "timestamp": "2026-01-01T00:00:00Z",
                    "targetId": "a0000001",
                    "replacement": null
                }"#,
            )
            .unwrap(),
        ];
        state.leaf_id = Some("a0000004".into());
    }
    let redactor = Redactor::new(&["fake-boundary-value".into()]);
    let hits = store.recall(Query::Search("evidence"), &redactor);
    assert_eq!(hits.items.len(), 1);
    assert!(!hits.items[0].text.contains("fake-boundary-value"));
    assert!(
        store
            .recall(Query::Search("fake-boundary-value"), &redactor)
            .items
            .is_empty()
    );
    let id = store.header().id;
    for hidden in ["a0000001", "a0000002", "a0000009"] {
        let result = store.recall(Query::Read(&[SourceRef::for_entry(&id, hidden)]), &redactor);
        assert!(result.items.is_empty() && !result.limited);
    }
    assert!(
        store
            .recall(
                Query::Search("evidence"),
                &Redactor::with_completeness(&[], false)
            )
            .limited
    );
}
