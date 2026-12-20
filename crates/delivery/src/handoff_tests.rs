//! Limits of the frozen handoff packet and validation of branch names and
//! delivery ids. The limits are the documented values (64 KiB handoff,
//! 120-byte branch), written as literals so that a changed constant fails.

use super::*;

const HANDOFF_LIMIT_ERROR: &str = "delivery handoff exceeds 64 KiB";
const INVALID_ITEM_ERROR: &str = "delivery handoff contains an invalid item";
const INVALID_BRANCH_ERROR: &str = "invalid delivery branch";

fn no_items() -> Vec<(String, String)> {
    Vec::new()
}

fn target(root: &Path) -> Target {
    Target {
        repository: root.to_path_buf(),
        common_dir: root.join(".git"),
    }
}

#[test]
fn handoff_accepts_an_objective_of_exactly_64_kib_and_refuses_one_byte_more() {
    let objective = "o".repeat(65_536);
    let packet = handoff(&objective, no_items()).unwrap();
    assert_eq!(packet.objective, objective);
    assert_eq!(packet.bytes, 65_536);

    assert_eq!(
        handoff(&"o".repeat(65_537), no_items()).unwrap_err(),
        HANDOFF_LIMIT_ERROR
    );
}

#[test]
fn handoff_items_fill_the_64_kib_limit_inclusively() {
    // 1 objective byte + 1 label byte + 65534 text bytes = 65536 bytes.
    let packet = handoff("o", [("l".to_string(), "t".repeat(65_534))]).unwrap();
    assert_eq!(packet.bytes, 65_536);
    assert_eq!(packet.items.len(), 1);

    assert_eq!(
        handoff("o", [("l".to_string(), "t".repeat(65_535))]).unwrap_err(),
        HANDOFF_LIMIT_ERROR
    );
}

#[test]
fn handoff_refuses_a_blank_label_or_a_nul_byte_in_label_or_text() {
    for (label, text) in [("  ", "text"), ("la\0bel", "text"), ("label", "te\0xt")] {
        assert_eq!(
            handoff("objective", [(label.to_string(), text.to_string())]).unwrap_err(),
            INVALID_ITEM_ERROR,
            "label {label:?}, text {text:?}"
        );
    }
}

#[test]
fn requested_branch_of_120_bytes_is_accepted_and_121_bytes_refused() {
    let at_limit = format!("agent/{}", "a".repeat(114));
    assert_eq!(at_limit.len(), 120);
    assert_eq!(branch(Some(&at_limit), "objective").unwrap(), at_limit);

    let over_limit = format!("agent/{}", "a".repeat(115));
    assert_eq!(
        branch(Some(&over_limit), "objective").unwrap_err(),
        INVALID_BRANCH_ERROR
    );
}

#[test]
fn requested_branch_must_not_start_or_end_with_a_slash() {
    for candidate in ["/agent/x", "agent/x/"] {
        assert_eq!(
            branch(Some(candidate), "objective").unwrap_err(),
            INVALID_BRANCH_ERROR,
            "{candidate}"
        );
    }
}

#[test]
fn plan_refuses_an_empty_branch() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(
        plan(target(temp.path()), "d1", String::new()).unwrap_err(),
        INVALID_BRANCH_ERROR
    );
}

#[test]
fn plan_accepts_hyphen_and_underscore_in_a_delivery_id() {
    let temp = tempfile::tempdir().unwrap();
    for id in ["delivery-1", "delivery_1"] {
        let prepared = plan(target(temp.path()), id, "agent/test".into()).unwrap();
        assert_eq!(prepared.delivery_id, id);
        assert_eq!(
            prepared.path,
            temp.path().join(".otto/delivery-worktrees").join(id)
        );
    }
    assert_eq!(
        plan(target(temp.path()), "delivery.1", "agent/test".into()).unwrap_err(),
        "invalid delivery id"
    );
}

#[test]
fn delivery_id_is_24_hex_characters_and_changes_with_each_bound_fact() {
    let first = target(Path::new("/target"));
    let digest = "b".repeat(64);
    let id = delivery_id(&first, "agent/a", &digest);
    assert_eq!(id.len(), 24, "{id}");
    assert!(
        id.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "{id}"
    );
    assert_eq!(delivery_id(&first, "agent/a", &digest), id);

    let other_repository = target(Path::new("/other"));
    assert_ne!(delivery_id(&other_repository, "agent/a", &digest), id);
    assert_ne!(delivery_id(&first, "agent/b", &digest), id);
    assert_ne!(delivery_id(&first, "agent/a", &"c".repeat(64)), id);

    let temp = tempfile::tempdir().unwrap();
    let prepared = plan(target(temp.path()), &id, "agent/a".into()).unwrap();
    assert_eq!(prepared.delivery_id, id);
}
