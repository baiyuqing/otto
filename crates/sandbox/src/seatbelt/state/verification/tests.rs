//! Unit tests for the identity and descriptor re-validation predicates.
//!
//! Each predicate is checked with an input that passes, and with inputs that
//! fail exactly one of its conditions, so a predicate that ignores one
//! condition is reported.

use super::*;
use crate::seatbelt::state::tests::{chmod, make_directory, make_file, symlink, temp_base};

/// A parent directory holding an owner-only directory `child` and an
/// owner-only regular file `file`, with the parent held open.
struct Fixture {
    _base: tempfile::TempDir,
    base: String,
    parent: OwnedFd,
    child: String,
    child_identity: Identity,
    file: String,
    file_identity: Identity,
}

fn fixture() -> Fixture {
    let (directory, base) = temp_base();
    let parent_path = make_directory(&profile::join(&base, "parent"), 0o700);
    let child = make_directory(&profile::join(&parent_path, "child"), 0o700);
    let file = make_file(&profile::join(&parent_path, "file"), 0o600);
    let parent = open_state_directory_path(&parent_path).expect("open parent");
    let child_identity = identity_of(&child);
    let file_identity = identity_of(&file);
    Fixture {
        _base: directory,
        base,
        parent,
        child,
        child_identity,
        file,
        file_identity,
    }
}

fn identity_of(path: &str) -> Identity {
    let stat = nix::sys::stat::lstat(path).expect("lstat fixture");
    identity_from(&stat)
}

fn uid() -> u32 {
    nix::unistd::Uid::effective().as_raw()
}

#[test]
fn edge_matches_requires_the_name_kind_mode_owner_and_identity() {
    let fixture = fixture();
    let parent = fixture.parent.as_fd();
    let id = fixture.child_identity;
    assert!(edge_matches(parent, "child", id, true, 0o700, uid()));
    assert!(edge_matches(
        parent,
        "file",
        fixture.file_identity,
        false,
        0o600,
        uid()
    ));

    assert!(
        !edge_matches(parent, "..", id, true, 0o700, uid()),
        "an invalid name was accepted"
    );
    assert!(
        !edge_matches(parent, "missing", id, true, 0o700, uid()),
        "a missing entry was accepted"
    );
    assert!(
        !edge_matches(parent, "child", fixture.file_identity, true, 0o700, uid()),
        "a secure entry with another identity was accepted"
    );
    assert!(
        !edge_matches(parent, "child", id, true, 0o755, uid()),
        "an entry whose mode differs from the expected mode was accepted"
    );
    assert!(
        !edge_matches(parent, "child", id, false, 0o700, uid()),
        "a directory was accepted as a regular file"
    );
    assert!(
        !edge_matches(parent, "child", id, true, 0o700, uid().wrapping_add(1)),
        "an entry with another owner was accepted"
    );
}

#[test]
fn edge_identity_matches_requires_the_kind_and_identity_but_not_the_mode() {
    let fixture = fixture();
    let parent = fixture.parent.as_fd();
    let id = fixture.child_identity;
    chmod(&fixture.child, 0o500);
    assert!(
        edge_identity_matches(parent, "child", id, true),
        "a directory whose mode changed was rejected"
    );
    chmod(&fixture.child, 0o700);
    assert!(edge_identity_matches(
        parent,
        "file",
        fixture.file_identity,
        false
    ));

    assert!(
        !edge_identity_matches(parent, ".", id, true),
        "an invalid name was accepted"
    );
    assert!(
        !edge_identity_matches(parent, "missing", id, true),
        "a missing entry was accepted"
    );
    assert!(
        !edge_identity_matches(parent, "child", fixture.file_identity, true),
        "a directory with another identity was accepted"
    );
    assert!(
        !edge_identity_matches(parent, "child", id, false),
        "a directory was accepted as a regular file"
    );
}

#[test]
fn descriptor_matches_expected_requires_the_kind_mode_owner_and_identity() {
    let fixture = fixture();
    let child = open_state_directory_at(fixture.parent.as_fd(), "child").expect("open child");
    let id = fixture.child_identity;
    assert!(descriptor_matches_expected(&child, id, true, 0o700, uid()));

    assert!(
        !descriptor_matches_expected(&child, fixture.file_identity, true, 0o700, uid()),
        "a secure descriptor with another identity was accepted"
    );
    assert!(
        !descriptor_matches_expected(&child, id, true, 0o755, uid()),
        "a descriptor whose mode differs from the expected mode was accepted"
    );
    assert!(
        !descriptor_matches_expected(&child, id, false, 0o700, uid()),
        "a directory descriptor was accepted as a regular file"
    );
}

#[test]
fn descriptor_matches_facts_requires_a_directory_with_the_recorded_identity() {
    let fixture = fixture();
    let child = open_state_directory_at(fixture.parent.as_fd(), "child").expect("open child");
    let facts = lstat_facts(&fixture.child).expect("lstat child");
    assert!(descriptor_matches_facts(&child, facts));

    let other = Facts {
        identity: fixture.file_identity,
        ..facts
    };
    assert!(
        !descriptor_matches_facts(&child, other),
        "a directory descriptor with another identity was accepted"
    );

    let file = nix::fcntl::open(
        fixture.file.as_str(),
        OFlag::O_RDONLY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .expect("open file");
    let file_facts = lstat_facts(&fixture.file).expect("lstat file");
    assert!(
        !descriptor_matches_facts(&file, file_facts),
        "a regular-file descriptor was accepted as a directory"
    );
}

#[test]
fn directory_still_matches_requires_the_path_to_name_the_open_directory() {
    let fixture = fixture();
    let child = open_state_directory_at(fixture.parent.as_fd(), "child").expect("open child");
    assert!(directory_still_matches(&fixture.child, &child));

    let moved = profile::join(&fixture.base, "moved-child");
    std::fs::rename(&fixture.child, &moved).expect("move child");
    make_directory(&fixture.child, 0o700);
    assert!(
        !directory_still_matches(&fixture.child, &child),
        "a path naming a replacement directory was accepted"
    );

    std::fs::remove_dir(&fixture.child).expect("remove replacement");
    symlink(&moved, &fixture.child);
    assert!(
        !directory_still_matches(&fixture.child, &child),
        "a symlink to the open directory was accepted"
    );
    assert!(directory_still_matches(&moved, &child));
}
