//! The rebind requirement is part of the record phase; the metadata entry is
//! only its stored form.
use super::*;
use crate::memory::RecordPhase;

const MARKER_ENTRY: &str = "\"evidence.condition_changed\":\"true\"";

/// A needs-review dependent record that requires a rebind, and its source.
fn flagged(store: &FileStore) -> (Record, Record) {
    let scope = user(store);
    let source = put(store, "a", &scope, "", "source");
    let dependent = dependent(store, &scope, "b", &source);
    let flagged = store
        .set_state(&StoreSetStateRequest {
            reference: record_ref(&scope, "b"),
            expected_revision: dependent.revision,
            state: RecordState::NeedsReview,
            superseded_by: String::new(),
            reason: "check".into(),
            changed_at: at(10),
        })
        .unwrap();
    (source, flagged)
}

fn file_text(store: &FileStore, id: &str) -> String {
    fs::read_to_string(record_path(store, id)).unwrap()
}

#[test]
fn a_phase_with_a_rebind_requirement_cannot_become_active() {
    for phase in [
        RecordPhase::NeedsReview {
            rebind_required: true,
        },
        RecordPhase::Superseded {
            rebind_required: true,
        },
        RecordPhase::Retracted {
            rebind_required: true,
        },
    ] {
        assert!(phase.activated().is_err(), "{phase:?}");
        assert!(phase.in_state(RecordState::Active).is_err(), "{phase:?}");
        assert!(phase.rebound().activated().is_ok(), "{phase:?}");
    }
    assert!(!RecordPhase::Active.rebind_required());
    assert!(RecordPhase::Active.needs_rebind().rebind_required());
    assert_eq!(
        RecordPhase::Active.needs_rebind().state(),
        RecordState::NeedsReview
    );
}

#[test]
fn record_files_with_and_without_the_marker_round_trip_byte_identically() {
    let (_dir, store) = open_temp();
    let (_, flagged) = flagged(&store);
    assert!(flagged.rebind_required());
    assert!(!flagged.metadata.contains_key(evidence::CONDITION_CHANGED));
    let with_marker = file_text(&store, "b");
    assert!(with_marker.contains(MARKER_ENTRY), "{with_marker}");
    let parsed = format::parse_record("b", &with_marker).unwrap();
    assert_eq!(parsed, flagged);
    assert_eq!(format::encode_record_file(&parsed).unwrap(), with_marker);

    let without_marker = file_text(&store, "a");
    assert!(!without_marker.contains("condition_changed"));
    let parsed = format::parse_record("a", &without_marker).unwrap();
    assert_eq!(format::encode_record_file(&parsed).unwrap(), without_marker);
}

#[test]
fn a_retracted_record_keeps_its_stored_marker_through_load_and_save() {
    let (_dir, store) = open_temp();
    let (_, flagged) = flagged(&store);
    let retracted = store
        .set_state(&StoreSetStateRequest {
            reference: record_ref(&flagged.scope, "b"),
            expected_revision: flagged.revision,
            state: RecordState::Retracted,
            superseded_by: String::new(),
            reason: "wrong".into(),
            changed_at: at(11),
        })
        .unwrap();
    let text = file_text(&store, "b");
    assert!(text.contains(MARKER_ENTRY));
    let parsed = format::parse_record("b", &text).unwrap();
    assert_eq!(parsed, retracted);
    assert_eq!(format::encode_record_file(&parsed).unwrap(), text);
}

#[test]
fn an_active_file_with_the_marker_loads_as_needs_review_that_requires_a_rebind() {
    let (_dir, store) = open_temp();
    let scope = user(&store);
    let source = put(&store, "a", &scope, "", "source");
    dependent(&store, &scope, "b", &source);
    let text = file_text(&store, "b");
    assert!(text.contains("\nstate: \"active\"\n"));
    let edited = text.replacen(
        "\"evidence.applicability\"",
        "\"evidence.condition_changed\":\"true\",\"evidence.applicability\"",
        1,
    );
    assert_ne!(edited, text);
    let parsed = format::parse_record("b", &edited).unwrap();
    assert_eq!(parsed.state(), RecordState::NeedsReview);
    assert!(parsed.rebind_required());
    assert_eq!(parsed.state_reason, evidence::RECONCILED_REASON);
    assert!(!parsed.metadata.contains_key(evidence::CONDITION_CHANGED));

    // Lock-free and locked reads report the same state for the same file.
    fs::write(record_path(&store, "b"), &edited).unwrap();
    let reference = record_ref(&scope, "b");
    let listed = store.list(&list_request_all(&scope)).unwrap();
    let listed = listed.records.iter().find(|r| r.id == "b").unwrap().clone();
    assert_eq!(listed.phase, parsed.phase);
    assert_eq!(store.get(&reference).unwrap().phase, parsed.phase);
}

fn list_request_all(scope: &Scope) -> crate::memory::ListRequest {
    let mut request = super::super::lifecycle::list_request(scope);
    request.states = RecordState::ALL.to_vec();
    request
}

#[test]
fn an_invalid_marker_value_is_rejected_when_the_file_is_parsed() {
    let (_dir, store) = open_temp();
    let (_, _) = flagged(&store);
    let text =
        file_text(&store, "b").replace(MARKER_ENTRY, "\"evidence.condition_changed\":\"yes\"");
    assert!(format::parse_record("b", &text).is_err());
}

#[test]
fn upsert_with_the_marker_stores_needs_review_for_insert_and_update() {
    let (_dir, store) = open_temp();
    let scope = user(&store);
    let mut inserted = sample_record("x", &scope, "", "text");
    inserted
        .metadata
        .insert(evidence::CONDITION_CHANGED.into(), "true".into());
    let inserted = store
        .upsert(&UpsertRequest {
            record: inserted,
            expected_revision: None,
        })
        .unwrap();
    assert_eq!(inserted.state(), RecordState::NeedsReview);
    assert!(inserted.rebind_required());
    assert!(!inserted.metadata.contains_key(evidence::CONDITION_CHANGED));

    let plain = put(&store, "y", &scope, "", "text");
    let mut changed = plain.clone();
    changed
        .metadata
        .insert(evidence::CONDITION_CHANGED.into(), "true".into());
    let updated = store
        .upsert(&UpsertRequest {
            record: changed,
            expected_revision: Some(plain.revision),
        })
        .unwrap();
    assert_eq!(updated.state(), RecordState::NeedsReview);
    assert!(updated.rebind_required());
}

#[test]
fn verify_and_set_state_refuse_to_activate_a_record_that_requires_a_rebind() {
    let (_dir, store) = open_temp();
    let (_, flagged) = flagged(&store);
    assert!(verify(&store, &flagged).is_err());
    let activate = store.set_state(&StoreSetStateRequest {
        reference: record_ref(&flagged.scope, "b"),
        expected_revision: flagged.revision,
        state: RecordState::Active,
        superseded_by: String::new(),
        reason: String::new(),
        changed_at: at(12),
    });
    assert!(activate.is_err());
    let stored = get(&store, &flagged);
    assert_eq!(stored.revision, flagged.revision);
    assert!(stored.rebind_required());
}

#[test]
fn an_accepted_needs_review_candidate_on_an_evidence_record_requires_a_rebind() {
    let (_dir, store) = open_temp();
    let scope = user(&store);
    let source = put(&store, "a", &scope, "", "source");
    let dependent = dependent(&store, &scope, "b", &source);
    store
        .propose(&[proposal(
            &scope,
            "cand-1",
            CandidateAction::NeedsReview,
            "b",
            dependent.revision,
        )])
        .unwrap();
    store.review(&accept(&scope, "cand-1", "")).unwrap();
    let stored = get(&store, &dependent);
    assert_eq!(stored.state(), RecordState::NeedsReview);
    assert!(stored.rebind_required());
    assert!(verify(&store, &stored).is_err());
}

#[test]
fn restore_never_produces_an_active_record_that_requires_a_rebind() {
    let (_dir, store) = open_temp();
    let (_, flagged) = flagged(&store);
    let restore = |revision: u64, expected: u64| {
        store.restore(&StoreRestoreRequest {
            reference: record_ref(&flagged.scope, "b"),
            revision,
            expected_revision: expected,
            restored_at: at(30),
        })
    };
    // The current record requires a rebind.
    assert!(restore(1, flagged.revision).is_err());

    // Rebind and verify: the record is active again at revision 4.
    let mut next = flagged.clone();
    evidence::bind(&mut next.metadata, &[], "independent", false).unwrap();
    next.phase = next.phase.rebound();
    let rebound = store
        .upsert(&UpsertRequest {
            record: next,
            expected_revision: Some(flagged.revision),
        })
        .unwrap();
    assert!(!rebound.rebind_required());
    let active = verify(&store, &rebound).unwrap();
    assert_eq!(active.state(), RecordState::Active);

    // Revision 2 required a rebind: it cannot be restored as active.
    let refused = restore(flagged.revision, active.revision).unwrap_err();
    assert!(
        refused.to_string().contains("explicit rebinding"),
        "{refused}"
    );
    assert_eq!(get(&store, &active).revision, active.revision);
    // Revision 1 did not: the restored record is active without a requirement.
    let restored = restore(1, active.revision).unwrap();
    assert_eq!(restored.phase, RecordPhase::Active);
}
