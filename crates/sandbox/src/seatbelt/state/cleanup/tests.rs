//! Unit tests for the teardown of a state tree.

use super::*;
use crate::seatbelt::state::tests::{assert_no_leaves, chmod, make_directory, temp_base, text};

#[test]
fn safe_state_leaf_accepts_only_a_prefixed_direct_child_of_a_clean_parent() {
    let cases = [
        ("/cache", "/cache/otto-sandbox-0123", true),
        ("/cache", "/cache/./otto-sandbox-0123", false),
        ("/cache", "/cache//otto-sandbox-0123", false),
        ("/cache", "/other/otto-sandbox-0123", false),
        ("/cache", "/cache/nested/otto-sandbox-0123", false),
        ("/cache", "/cache/unrelated-directory-name", false),
        ("/cache", "/cache/otto-sandbox-", false),
        ("/cache/", "/cache/otto-sandbox-0123", false),
        ("cache", "cache/otto-sandbox-0123", false),
        ("", "/otto-sandbox-0123", false),
        ("/cache", "", false),
    ];
    for (parent, root, expected) in cases {
        assert_eq!(
            safe_state_leaf(parent, root),
            expected,
            "parent {parent:?}, root {root:?}"
        );
    }
}

#[test]
fn valid_state_entry_name_accepts_only_a_single_component() {
    for name in ["tmp", "profile.sb", "otto-sandbox-0123", "..."] {
        assert!(valid_state_entry_name(name), "{name:?} was rejected");
    }
    for name in ["", ".", "..", "a/b", "/tmp", "tmp/"] {
        assert!(!valid_state_entry_name(name), "{name:?} was accepted");
    }
}

/// A hand-built tree `parent/otto-sandbox-test/tmp/keep`, every directory
/// owner-only, with the parent and root held open.
struct Tree {
    _base: tempfile::TempDir,
    root: String,
    marker: String,
    parent_file: OwnedFd,
    root_file: OwnedFd,
    root_identity: Identity,
    children: HashMap<String, Identity>,
}

const TREE_LEAF: &str = "otto-sandbox-test";

fn tree() -> Tree {
    let (directory, base) = temp_base();
    let parent = make_directory(&profile::join(&base, "parent"), 0o700);
    let root = make_directory(&profile::join(&parent, TREE_LEAF), 0o700);
    let temp = make_directory(&profile::join(&root, "tmp"), 0o700);
    let marker = profile::join(&temp, "keep");
    std::fs::write(&marker, b"keep").expect("write marker");
    let parent_file = open_state_directory_path(&parent).expect("open parent");
    let root_file = open_state_directory_at(parent_file.as_fd(), TREE_LEAF).expect("open root");
    let root_identity = identity_from(&descriptor_stat(&root_file).expect("stat root"));
    let temp_identity = identity_from(&nix::sys::stat::lstat(temp.as_str()).expect("lstat tmp"));
    Tree {
        _base: directory,
        root,
        marker,
        parent_file,
        root_file,
        root_identity,
        children: HashMap::from([("tmp".to_string(), temp_identity)]),
    }
}

/// The root name and descriptor are checked before anything inside the root
/// is touched, so a mismatch leaves the whole tree in place.
#[test]
fn cleanup_state_root_touches_nothing_when_the_root_does_not_match() {
    let wrong_identity = tree();
    assert_eq!(
        cleanup_state_root(
            &wrong_identity.parent_file,
            &wrong_identity.root_file,
            TREE_LEAF,
            Identity::default(),
            &wrong_identity.children,
        ),
        Err(Error::Cleanup)
    );
    assert_eq!(
        std::fs::read(&wrong_identity.marker).expect("read marker"),
        b"keep",
        "contents of a root with another identity were removed"
    );

    let invalid_name = tree();
    assert_eq!(
        cleanup_state_root(
            &invalid_name.parent_file,
            &invalid_name.root_file,
            "..",
            invalid_name.root_identity,
            &invalid_name.children,
        ),
        Err(Error::Cleanup)
    );
    assert_eq!(
        std::fs::read(&invalid_name.marker).expect("read marker"),
        b"keep",
        "contents of a root named by an invalid entry name were removed"
    );

    let matching = tree();
    cleanup_state_root(
        &matching.parent_file,
        &matching.root_file,
        TREE_LEAF,
        matching.root_identity,
        &matching.children,
    )
    .expect("remove a matching tree");
    assert!(
        std::fs::symlink_metadata(&matching.root).is_err(),
        "the matching root remains"
    );
}

/// Sets an access control entry with `/bin/chmod +a`, the macOS interface for
/// ACLs.
fn add_acl_entry(path: &str, entry: &str) {
    let status = std::process::Command::new("/bin/chmod")
        .args(["+a", entry, path])
        .status()
        .expect("run /bin/chmod +a");
    assert!(status.success(), "chmod +a failed: {status}");
}

/// Restores owner access and drops every ACL entry, so the temporary
/// directory can be removed whatever the cleanup under test did.
fn restore_access(path: &str) {
    if std::fs::symlink_metadata(path).is_err() {
        return;
    }
    chmod(path, 0o700);
    let _ = std::process::Command::new("/bin/chmod")
        .args(["-N", path])
        .status();
}

/// A directory whose mode grants the owner nothing, but whose ACL still lets
/// the owner list and search it, is opened; cleanup must then restore the
/// owner bits through that descriptor before it can unlink the entries.
#[test]
fn close_restores_owner_bits_on_a_directory_opened_through_an_acl() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let state = create(&workspace, &cache).expect("create state");
    let locked = make_directory(
        &profile::join(&text(&state.directories.cache), "locked"),
        0o700,
    );
    std::fs::write(profile::join(&locked, "entry"), b"entry").expect("write entry");
    chmod(&locked, 0o000);
    add_acl_entry(&locked, "group:everyone allow list,search");

    let closed = state.close();
    restore_access(&locked);
    assert_eq!(closed, Ok(()));
    assert_no_leaves(&cache);
}

/// An empty directory the owner cannot open is removed by its parent entry
/// once the entry is proven to still name the inode just examined.
#[test]
fn close_removes_an_empty_directory_the_owner_cannot_open() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let state = create(&workspace, &cache).expect("create state");
    let closed_directory = make_directory(
        &profile::join(&text(&state.directories.cache), "closed"),
        0o700,
    );
    chmod(&closed_directory, 0o000);

    let closed = state.close();
    restore_access(&closed_directory);
    assert_eq!(closed, Ok(()));
    assert_no_leaves(&cache);
}
