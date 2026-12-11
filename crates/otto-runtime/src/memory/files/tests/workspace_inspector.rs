use super::*;
use crate::memory::evidence::{self, Evidence, EvidenceProvenance};
use otto_core::agent::memory::RecordStatus;

fn scope() -> Scope {
    Scope::new(NAMESPACE_WORKSPACE, "inspected-workspace")
}

fn inventory(scope: &Scope) -> ListRequest {
    ListRequest {
        scopes: vec![scope.clone()],
        include_expired: true,
        limit: 20,
        ..Default::default()
    }
}

#[test]
fn workspace_inspector_checks_effectiveness_and_scope() {
    let (_dir, store) = open_temp();
    let scope = scope();
    let active = put(&store, "active", &scope, "", "active body");
    let user = user(&store);
    put(&store, "standing", &user, "standing", "standing body");
    let foreign = Scope::new(NAMESPACE_WORKSPACE, "foreign-workspace");
    put(&store, "foreign", &foreign, "", "foreign body");
    let mut expired = sample_record("expired", &scope, "", "expired body");
    expired.expires_at = Some(at(10));
    let mut reviewed = sample_record("review-due", &scope, "", "review-due body");
    reviewed.review_at = Some(at(10));
    for record in [expired, reviewed] {
        store
            .upsert(&UpsertRequest {
                record,
                expected_revision: None,
            })
            .unwrap();
    }
    let retracted = put(&store, "retracted", &scope, "", "retracted body");
    store
        .set_state(&StoreSetStateRequest {
            reference: record_ref(&scope, &retracted.id),
            expected_revision: retracted.revision,
            state: RecordState::Retracted,
            superseded_by: String::new(),
            reason: String::new(),
            changed_at: at(10),
        })
        .unwrap();
    let superseded = put(&store, "superseded", &scope, "", "superseded body");
    store
        .set_state(&StoreSetStateRequest {
            reference: record_ref(&scope, &superseded.id),
            expected_revision: superseded.revision,
            state: RecordState::Superseded,
            superseded_by: active.id.clone(),
            reason: String::new(),
            changed_at: at(10),
        })
        .unwrap();
    let forgotten = put(&store, "forgotten", &scope, "", "forgotten body");
    store
        .forget(&StoreForgetRequest {
            reference: record_ref(&scope, &forgotten.id),
            expected_revision: forgotten.revision,
            forgotten_at: at(10),
        })
        .unwrap();
    let mut selected = [
        "active",
        "expired",
        "review-due",
        "retracted",
        "superseded",
        "forgotten",
        "missing",
    ]
    .iter()
    .map(|id| record_ref(&scope, id))
    .collect::<Vec<_>>();
    selected.extend([
        record_ref(&user, "standing"),
        record_ref(&foreign, "foreign"),
    ]);
    let (page, status) = store
        .workspace_inventory(&inventory(&scope), &selected)
        .unwrap();
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].id, active.id);
    assert_eq!(
        status
            .into_iter()
            .map(|record| record.status)
            .collect::<Vec<_>>(),
        [
            RecordStatus::Active,
            RecordStatus::Expired,
            RecordStatus::NeedsReview,
            RecordStatus::Retracted,
            RecordStatus::Superseded {
                replacement_id: active.id
            },
            RecordStatus::Forgotten,
            RecordStatus::Unknown,
            RecordStatus::Active,
            RecordStatus::Unknown,
        ]
    );
    assert_eq!(
        store
            .workspace_detail(&selected[0], "1")
            .unwrap()
            .as_deref(),
        Some("active body")
    );
    // Exclude only the foreign record here: the backend honors the explicit
    // scope in the reference; the controller never accepts a scope from UI.
    for reference in &selected[1..8] {
        assert!(store.workspace_detail(reference, "1").unwrap().is_none());
    }
}

#[test]
fn workspace_inspector_does_not_reconcile_stale_evidence_on_disk() {
    let (_dir, store) = open_temp();
    let scope = scope();
    let mut source = put(&store, "source", &scope, "", "source body");
    let mut dependent = sample_record("dependent", &scope, "", "dependent body");
    evidence::bind(
        &mut dependent.metadata,
        &[Evidence::Record {
            id: source.id.clone(),
            revision: source.revision,
            provenance: EvidenceProvenance::User,
        }],
        "only when the source is current",
        false,
    )
    .unwrap();
    let dependent = store
        .upsert(&UpsertRequest {
            record: dependent,
            expected_revision: None,
        })
        .unwrap();
    let reference = record_ref(&scope, &dependent.id);
    let path = record_path(&store, &dependent.id);
    let before = fs::read(&path).unwrap();
    // An edit outside the service leaves evidence stale until reconciliation.
    source.revision += 1;
    store.put_record(&source).unwrap();
    assert_eq!(store.workspace_detail(&reference, "1").unwrap(), None);
    let (page, selected) = store
        .workspace_inventory(&inventory(&scope), &[reference])
        .unwrap();
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].id, source.id);
    assert_eq!(selected[0].status, RecordStatus::NeedsReview);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn workspace_inspector_does_not_show_bodies_when_forget_is_uncertain() {
    let (_dir, store) = open_temp();
    let scope = scope();
    let record = put(&store, "unverified", &scope, "", "must stay hidden");
    let reference = record_ref(&scope, &record.id);
    fs::write(
        store.root().join("tombstones/unverified.json"),
        "incomplete tombstone",
    )
    .unwrap();
    assert!(store.workspace_detail(&reference, "1").unwrap().is_none());
    let (page, selected) = store
        .workspace_inventory(&inventory(&scope), &[reference])
        .unwrap();
    assert!(page.records.is_empty());
    assert_eq!(selected[0].status, RecordStatus::Unknown);
}

#[test]
fn workspace_inspector_reapplies_store_content_guard() {
    let (_dir, store) = open_temp();
    let scope = scope();
    let record = put(&store, "guarded", &scope, "", "harmless placeholder body");
    let path = record_path(&store, &record.id);
    let raw = fs::read_to_string(&path).unwrap();
    let unguarded = raw.replace(
        "harmless placeholder body",
        "password = synthetic-example-only",
    );
    assert_ne!(raw, unguarded);
    fs::write(&path, unguarded).unwrap();
    let reference = record_ref(&scope, &record.id);
    assert!(store.workspace_detail(&reference, "1").unwrap().is_none());
    assert!(
        store
            .workspace_inventory(&inventory(&scope), &[])
            .unwrap()
            .0
            .records
            .is_empty()
    );
}
