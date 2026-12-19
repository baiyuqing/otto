//! Recovery of a published claim: manifest size and identity checks, and the
//! checks on each member that survived an interrupted removal.

use super::tests::*;
use super::*;
use std::fs;

/// A retention clock one minute past the retention window from now, so
/// every file this test writes is old enough without changing its mtime.
fn later() -> SystemTime {
    SystemTime::now() + RETENTION + Duration::from_secs(60)
}

const MANIFEST_LIMIT: usize = 4 * 1024 * 1024;

/// Publishes the claim for the family of `journal`, as a collector does
/// before it unlinks anything, then drops the family's locks as an
/// interrupted collector would.
fn publish_claim(journal: &Path, now: SystemTime) -> PathBuf {
    let dir = fsops::open_dir_no_follow(journal.parent().unwrap()).unwrap();
    let candidate = Candidate {
        dir: &dir,
        id: ROOT_ID,
        live_journal: journal,
        cutoff: now - RETENTION,
    };
    let family = candidate.scan(&names(&dir).unwrap()).unwrap();
    let locks = candidate.lock(&family).unwrap();
    claim::publish(&dir, ROOT_ID, &family).unwrap();
    drop(locks);
    journal.with_file_name(claim::name(ROOT_ID))
}

fn recovered(fx: &Fixture, now: SystemTime) -> ExpiryReport {
    expire_after_release(fx.root.path(), now)
}

fn failed(fx: &Fixture, now: SystemTime) -> ExpiryReport {
    expire_until(fx.root.path(), now, |report| report.failed > 0)
}

const EXPIRED_ONE: ExpiryReport = ExpiryReport {
    expired: 1,
    skipped: 0,
    failed: 0,
};

const FAILED_ONE: ExpiryReport = ExpiryReport {
    expired: 0,
    skipped: 0,
    failed: 1,
};

/// A family with a sidecar, an event segment and a child session.
fn family_with_members(fx: &Fixture) -> (PathBuf, PathBuf, PathBuf) {
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let inbox = journal.with_extension("inbox.json");
    fs::write(&inbox, "[]").unwrap();
    let events = journal.with_extension("events");
    fs::create_dir(&events).unwrap();
    let segment = events.join(SEGMENT);
    fs::write(&segment, "synthetic segment").unwrap();
    fx.child(&journal, &journal);
    (journal, inbox, segment)
}

#[test]
fn recovery_removes_every_surviving_member_and_the_claim() {
    let fx = Fixture::new();
    let now = later();
    let (journal, inbox, segment) = family_with_members(&fx);
    let claim = publish_claim(&journal, now);
    assert_eq!(recovered(&fx, now), EXPIRED_ONE);
    for path in [&journal, &inbox, &segment, &journal.with_extension("")] {
        assert!(!path.exists(), "{}", path.display());
    }
    assert!(!segment.parent().unwrap().exists() && !claim.exists());
}

#[test]
fn recovery_keeps_a_sidecar_changed_after_publication() {
    let fx = Fixture::new();
    let now = later();
    let (journal, inbox, _) = family_with_members(&fx);
    let claim = publish_claim(&journal, now);
    fs::write(&inbox, "[\"written after the claim\"]").unwrap();
    assert_eq!(failed(&fx, now), FAILED_ONE);
    assert_eq!(
        fs::read_to_string(&inbox).unwrap(),
        "[\"written after the claim\"]"
    );
    assert!(journal.exists() && claim.exists());
}

#[test]
fn recovery_keeps_an_event_segment_changed_after_publication() {
    let fx = Fixture::new();
    let now = later();
    let (journal, _, segment) = family_with_members(&fx);
    let claim = publish_claim(&journal, now);
    fs::write(&segment, "segment written after the claim").unwrap();
    assert_eq!(failed(&fx, now), FAILED_ONE);
    assert_eq!(
        fs::read_to_string(&segment).unwrap(),
        "segment written after the claim"
    );
    assert!(journal.exists() && claim.exists());
}

#[test]
fn recovery_keeps_a_fenced_journal_another_descriptor_has_locked() {
    let fx = Fixture::new();
    let now = later();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    crate::lease::create_lease_dir(&journal, 60).unwrap();
    for _ in 0..2 {
        let (owner, _) = crate::lease::Lease::acquire(&journal).unwrap();
        owner.release().unwrap();
    }
    let fenced = journal.with_extension("lease").join("fenced-1.jsonl");
    fx.journal(&fenced, ROOT_ID, None);
    let claim = publish_claim(&journal, now);
    let holder = File::open(&fenced).unwrap();
    fsops::lock_exclusive(&holder).unwrap();
    assert_eq!(failed(&fx, now), FAILED_ONE);
    assert!(fenced.exists() && journal.exists() && claim.exists());
    drop(holder);
    assert_eq!(recovered(&fx, now), EXPIRED_ONE);
    assert!(!journal.with_extension("lease").exists() && !claim.exists());
}

#[test]
fn recovery_refuses_a_claim_with_a_second_hard_link() {
    let fx = Fixture::new();
    let now = later();
    let (journal, inbox, _) = family_with_members(&fx);
    let claim = publish_claim(&journal, now);
    let link = fx.root.path().join("claim-link");
    fs::hard_link(&claim, &link).unwrap();
    assert_eq!(failed(&fx, now), FAILED_ONE);
    assert!(journal.exists() && inbox.exists() && claim.exists());
    fs::remove_file(&link).unwrap();
    assert_eq!(recovered(&fx, now), EXPIRED_ONE);
}

#[test]
fn recovery_refuses_a_claim_for_another_session_id() {
    let fx = Fixture::new();
    let now = later();
    let (journal, inbox, _) = family_with_members(&fx);
    let claim = publish_claim(&journal, now);
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&claim).unwrap()).unwrap();
    manifest["id"] = serde_json::json!(OTHER_ID);
    fs::write(&claim, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(failed(&fx, now), FAILED_ONE);
    assert!(journal.exists() && inbox.exists() && claim.exists());
}

/// Rewrites the claim with leading whitespace so it is `len` bytes long and
/// its closing brace is the final byte.
fn pad_claim(claim: &Path, len: usize) {
    let manifest = fs::read(claim).unwrap();
    let mut padded = vec![b' '; len - manifest.len()];
    padded.extend_from_slice(&manifest);
    fs::write(claim, padded).unwrap();
}

#[test]
fn recovery_reads_a_claim_of_exactly_4_mib() {
    let fx = Fixture::new();
    let now = later();
    let (journal, inbox, _) = family_with_members(&fx);
    let claim = publish_claim(&journal, now);
    pad_claim(&claim, MANIFEST_LIMIT);
    assert_eq!(recovered(&fx, now), EXPIRED_ONE);
    assert!(!journal.exists() && !inbox.exists() && !claim.exists());
}

#[test]
fn recovery_refuses_a_claim_larger_than_4_mib() {
    let fx = Fixture::new();
    let now = later();
    let (journal, inbox, _) = family_with_members(&fx);
    let claim = publish_claim(&journal, now);
    pad_claim(&claim, MANIFEST_LIMIT + 1);
    assert_eq!(failed(&fx, now), FAILED_ONE);
    assert!(journal.exists() && inbox.exists() && claim.exists());
}

#[test]
fn recovery_refuses_a_child_deeper_than_eight_levels() {
    let fx = Fixture::new();
    let now = later();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let mut deepest = journal.clone();
    let mut relative = PathBuf::new();
    for _ in 0..8 {
        relative.push(deepest.file_stem().unwrap());
        deepest = fx.child(&deepest, &deepest.clone());
    }
    let claim = publish_claim(&journal, now);
    // A ninth level, recorded in the manifest as if it had been published.
    let ninth = fx.child(&deepest, &deepest);
    relative.push(deepest.file_stem().unwrap());
    let level8_dir = fsops::open_dir_no_follow(deepest.parent().unwrap()).unwrap();
    let ninth_dir = fsops::open_dir_no_follow(ninth.parent().unwrap()).unwrap();
    let ninth_name = ninth.file_name().unwrap().to_str().unwrap();
    let dir_name = deepest.file_stem().unwrap().to_str().unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&claim).unwrap()).unwrap();
    let files = manifest["files"].as_object_mut().unwrap();
    files.insert(
        relative.to_str().unwrap().to_string(),
        serde_json::to_value(stamp_at(&level8_dir, dir_name).unwrap()).unwrap(),
    );
    files.insert(
        relative.join(ninth_name).to_str().unwrap().to_string(),
        serde_json::to_value(stamp_at(&ninth_dir, ninth_name).unwrap()).unwrap(),
    );
    fs::write(&claim, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(failed(&fx, now), FAILED_ONE);
    assert!(journal.exists() && ninth.exists() && claim.exists());
}
