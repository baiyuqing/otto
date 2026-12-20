//! Validation of a receipt binding, observed through `ReceiptStore::prepare`:
//! a binding with any one invalid fact is refused and nothing is stored.

use super::*;
use crate::tests::binding;

/// A named change that makes exactly one fact of a valid binding invalid.
type InvalidCase = (&'static str, fn(&mut ReceiptBinding));

#[test]
fn a_binding_with_every_fact_valid_is_stored_as_prepared() {
    let store = ReceiptStore::in_memory();
    let valid = binding("approval-1");
    let stored = store.prepare(valid.clone()).unwrap();
    assert_eq!(stored.binding, valid);
    assert_eq!(stored.state, ReceiptState::Prepared);
    assert_eq!(store.get("approval-1").unwrap(), Some(stored));
}

#[test]
fn a_binding_with_one_invalid_fact_is_refused_and_not_stored() {
    let cases: [InvalidCase; 10] = [
        ("empty approval id", |binding| binding.approval_id.clear()),
        ("empty source workspace", |binding| {
            binding.source_workspace.clear()
        }),
        ("relative target repository", |binding| {
            binding.target_repository = "target".into()
        }),
        ("relative common directory", |binding| {
            binding.target_common_dir = "git/common".into()
        }),
        ("relative worktree", |binding| {
            binding.worktree = "target/.otto/delivery-worktrees/d1".into()
        }),
        ("invalid branch", |binding| {
            binding.branch = "agent/../x".into()
        }),
        ("39-digit base", |binding| binding.base = "a".repeat(39)),
        ("non-hex base", |binding| binding.base = "g".repeat(40)),
        ("63-digit handoff digest", |binding| {
            binding.handoff_digest = "b".repeat(63)
        }),
        ("non-hex handoff digest", |binding| {
            binding.handoff_digest = "g".repeat(64)
        }),
    ];
    for (name, change) in cases {
        let store = ReceiptStore::in_memory();
        let mut candidate = binding("approval-1");
        change(&mut candidate);
        assert_eq!(
            store.prepare(candidate.clone()).unwrap_err(),
            "delivery receipt binding is invalid",
            "{name}"
        );
        assert_eq!(store.get(&candidate.approval_id).unwrap(), None, "{name}");
    }
}
