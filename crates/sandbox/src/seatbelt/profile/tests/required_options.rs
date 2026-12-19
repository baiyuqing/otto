//! Tests for the cross-checks of the required options in `deny_roots.rs`
//! (each condition rejects on its own) and for the exact limit of
//! [`MAX_DYNAMIC_PATH_BYTES`] on the path text of the read rules.

use super::*;

fn synthetic(path: &str, kind: PathKind, executable: bool) -> ResolvedPath {
    ResolvedPath {
        path: path.to_string(),
        kind,
        executable,
    }
}

/// Makes `requested` resolve to `resolved`, leaving every other path to the
/// resolver installed before.
fn resolve_as(fixture: &mut Fixture, requested: &str, resolved: ResolvedPath) {
    let requested = requested.to_string();
    fixture
        .deps
        .override_resolve(move |path| (path == requested).then(|| Ok(resolved.clone())));
}

#[test]
fn the_unmodified_fixture_generates() {
    let fixture = new_fixture();
    assert!(fixture.generate().is_ok());
}

#[test]
fn rejects_a_shell_that_resolves_to_relative_text() {
    let mut fixture = new_fixture();
    let shell = fixture.options.shell.clone();
    resolve_as(
        &mut fixture,
        &shell,
        synthetic("shells/shell", PathKind::Regular, true),
    );
    fixture.assert_rejected("a shell resolved to relative text");
}

#[test]
fn rejects_a_shell_that_is_not_a_regular_file() {
    let mut fixture = new_fixture();
    let shell = fixture.options.shell.clone();
    resolve_as(
        &mut fixture,
        &shell,
        synthetic(&shell, PathKind::Directory, true),
    );
    fixture.assert_rejected("a shell resolved to an executable directory");
}

#[test]
fn rejects_a_shell_that_is_not_executable() {
    let mut fixture = new_fixture();
    fixture.options.shell = make_file(&join(&fixture.base, "plain-shell"), 0o600);
    fixture.assert_rejected("a non-executable shell");
}

#[test]
fn rejects_a_home_that_is_not_a_directory() {
    let mut fixture = new_fixture();
    fixture.options.home = make_file(&join(&fixture.base, "home-file"), 0o600);
    fixture.assert_rejected("a home that is a regular file");
}

#[test]
fn rejects_a_temp_directory_other_than_root_tmp() {
    let mut fixture = new_fixture();
    fixture.options.directories.temp = make_directory(&join(&fixture.base, "other-tmp")).into();
    fixture.assert_rejected("a temp directory outside the private root");
}

#[test]
fn rejects_a_cache_directory_other_than_root_cache() {
    let mut fixture = new_fixture();
    fixture.options.directories.cache = make_directory(&join(&fixture.base, "other-cache")).into();
    fixture.assert_rejected("a cache directory outside the private root");
}

#[test]
fn rejects_a_workspace_that_contains_the_private_root() {
    let mut fixture = new_fixture();
    let cache_base = join(&fixture.base, "user-cache");
    fixture.options.workspace = cache_base.clone();
    fixture.options.workspaces = vec![cache_base];
    fixture.assert_rejected("a workspace containing the private root");
}

#[test]
fn rejects_a_linked_worktree_that_contains_the_private_root() {
    let mut fixture = new_fixture();
    let cache_base = join(&fixture.base, "user-cache");
    fixture.options.workspaces.push(cache_base);
    fixture.assert_rejected("a linked worktree containing the private root");
}

#[test]
fn rejects_a_shell_inside_the_private_root() {
    let mut fixture = new_fixture();
    let root = fixture.directory(&fixture.options.directories.root);
    let shell = join(&root, "shell");
    resolve_as(
        &mut fixture,
        "/bin/sh",
        synthetic(&shell, PathKind::Regular, true),
    );
    fixture.options.shell = "/bin/sh".to_string();
    fixture.assert_rejected("a shell inside the private root");
}

/// The path bytes the read rules of `fixture` count without any configured
/// entry: the cache base, the temp and cache directories, and every built-in
/// denylist spelling.
fn baseline_path_bytes(fixture: &Fixture) -> usize {
    let resolved =
        resolve_required_options(&fixture.options, fixture.deps.resolve.as_ref()).expect("resolve");
    let mut writable = resolved.workspaces.clone();
    writable.push(fixture.directory(&resolved.directories.temp));
    writable.push(fixture.directory(&resolved.directories.cache));
    let policy = resolve_read_policy(
        &fixture.options,
        &resolved,
        &writable,
        fixture.deps.resolve.as_ref(),
    )
    .expect("baseline read policy");
    assert!(policy.exceptions.is_empty());
    policy.cache_base.len()
        + resolved.directories.temp.as_os_str().len()
        + resolved.directories.cache.as_os_str().len()
        + policy.deny_paths.iter().map(String::len).sum::<usize>()
}

/// A clean absolute path of exactly `length` bytes below `/otto-bound`, in
/// components of at most 200 bytes, that does not exist.
fn path_of_length(length: usize) -> String {
    let mut path = "/otto-bound".to_string();
    assert!(length > path.len() + 2);
    while path.len() < length {
        let room = length - path.len() - 1;
        // Never leave a single byte, which could not hold "/" plus a name.
        let take = if room > 200 && room - 200 < 2 {
            room - 2
        } else {
            room.min(200)
        };
        path.push('/');
        path.push_str(&"b".repeat(take));
    }
    assert_eq!(path.len(), length);
    path
}

#[test]
fn read_rule_path_bytes_may_reach_the_limit_exactly() {
    let mut fixture = new_fixture();
    let room = MAX_DYNAMIC_PATH_BYTES - baseline_path_bytes(&fixture);
    let at_limit = path_of_length(room);
    fixture.options.deny_read_paths = vec![at_limit.clone()];
    let profile = fixture.render();
    assert!(
        section(&profile, "READ-DENY").contains(&filter("subpath", &at_limit)),
        "the entry that reaches the limit exactly is rendered"
    );

    fixture.options.deny_read_paths = vec![path_of_length(room + 1)];
    fixture.assert_rejected("read rules one byte over the limit");
}
