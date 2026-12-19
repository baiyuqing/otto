//! Tests for path resolution and the string-level path functions in
//! `paths.rs`: what `resolve_path` accepts and how it classifies a path, the
//! stored spelling `canonical_filesystem_path` returns, and the results of
//! `clean`, `dir`, `depth`, `paths_overlap` and `sort_paths` for fixed inputs.

use super::*;

#[test]
fn resolve_path_rejects_relative_text_even_when_it_exists() {
    // "." exists relative to every working directory, so only the
    // absolute-path check can reject it.
    assert_eq!(resolve_path("."), Err(ResolveError::Rejected));
    assert_eq!(resolve_path(""), Err(ResolveError::Rejected));
}

#[test]
fn resolve_path_classifies_kind_and_executable_bits() {
    let temp = tempfile::tempdir().expect("temp dir");
    let base = canonical(temp.path().to_str().expect("utf-8 temp dir"));
    let plain = make_file(&join(&base, "plain"), 0o600);
    let program = make_file(&join(&base, "program"), 0o700);
    let group_only = make_file(&join(&base, "group-only"), 0o610);

    assert_eq!(
        resolve_path(&plain),
        Ok(ResolvedPath {
            path: plain.clone(),
            kind: PathKind::Regular,
            executable: false,
        })
    );
    assert_eq!(
        resolve_path(&program).map(|resolved| (resolved.kind, resolved.executable)),
        Ok((PathKind::Regular, true))
    );
    assert_eq!(
        resolve_path(&group_only).map(|resolved| resolved.executable),
        Ok(true),
        "any of the three execute bits makes a file executable"
    );
    assert_eq!(
        resolve_path(&base),
        Ok(ResolvedPath {
            path: base.clone(),
            kind: PathKind::Directory,
            executable: false,
        })
    );
    assert_eq!(
        resolve_path(&join(&base, "missing")),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn resolve_path_rejects_a_symlink_whose_target_name_holds_a_control_character() {
    let temp = tempfile::tempdir().expect("temp dir");
    let base = canonical(temp.path().to_str().expect("utf-8 temp dir"));
    let target = join(&base, "bad\u{1}name");
    std::fs::create_dir(&target).expect("create control-character directory");
    let link = join(&base, "link");
    symlink(&target, &link);

    assert!(valid_path_text(&link), "the link text itself is valid");
    assert_eq!(resolve_path(&link), Err(ResolveError::Rejected));
}

/// Whether the volume holding `base` matches names case-insensitively.
fn case_insensitive(base: &str) -> bool {
    let probe = join(base, "case-probe");
    std::fs::create_dir(&probe).expect("create probe");
    let insensitive = std::fs::metadata(join(base, "CASE-PROBE")).is_ok();
    std::fs::remove_dir(&probe).expect("remove probe");
    insensitive
}

#[test]
fn canonical_path_uses_the_stored_spelling_of_a_case_alias() {
    let temp = tempfile::tempdir().expect("temp dir");
    let base = canonical(temp.path().to_str().expect("utf-8 temp dir"));
    if !case_insensitive(&base) {
        println!("skipped: the test volume is case-sensitive");
        return;
    }
    // Siblings that sort before and after the target, so a choice that does
    // not compare device and inode picks a different name.
    make_directory(&join(&base, "0-first"));
    let target = make_directory(&join(&base, "mixed"));
    make_directory(&join(&base, "zz-last"));

    assert_eq!(
        canonical_filesystem_path(&join(&base, "MIXED")),
        Ok(target.clone())
    );
    assert_eq!(canonical_filesystem_path(&join(&base, "Mixed")), Ok(target));
}

#[test]
fn valid_resolved_requires_valid_absolute_clean_text() {
    let resolved = |path: &str| ResolvedPath {
        path: path.to_string(),
        kind: PathKind::Directory,
        executable: false,
    };
    assert!(valid_resolved(&resolved("/a/b")));
    assert!(valid_resolved(&resolved("/")));
    for invalid in [
        "relative",
        "relative/child",
        "/a/../b",
        "/a/",
        "/a\u{1}b",
        "",
    ] {
        assert!(!valid_resolved(&resolved(invalid)), "{invalid:?}");
    }
}

#[test]
fn is_absolute_requires_a_leading_slash() {
    assert!(is_absolute("/"));
    assert!(is_absolute("/a"));
    assert!(!is_absolute("a/b"));
    assert!(!is_absolute(""));
}

#[test]
fn clean_resolves_dot_dot_lexically() {
    for (input, expected) in [
        ("", "."),
        ("a/..", "."),
        ("a/../..", ".."),
        ("../a", "../a"),
        ("../..", "../.."),
        ("../../a/..", "../.."),
        ("a/b/../../..", ".."),
        ("/..", "/"),
        ("/../a", "/a"),
        ("/a/b/../c", "/a/c"),
        ("/a//b/./", "/a/b"),
    ] {
        assert_eq!(clean(input), expected, "clean({input:?})");
    }
}

#[test]
fn dir_returns_the_cleaned_parent() {
    assert_eq!(dir("/a/b"), "/a");
    assert_eq!(dir("/a"), "/");
    assert_eq!(dir("/"), "/");
    assert_eq!(dir("a"), ".");
}

#[test]
fn paths_overlap_in_both_directions_and_not_for_siblings() {
    assert!(paths_overlap("/a", "/a/b"));
    assert!(paths_overlap("/a/b", "/a"));
    assert!(paths_overlap("/a", "/a"));
    assert!(!paths_overlap("/a", "/ab"));
    assert!(!paths_overlap("/a/b", "/a/c"));
}

#[test]
fn depth_counts_components_below_the_root() {
    assert_eq!(depth("/"), 0);
    assert_eq!(depth("/a"), 1);
    assert_eq!(depth("/a/b"), 2);
    assert_eq!(depth("/a/b/../c/d"), 3);
}

#[test]
fn sort_paths_orders_shallowest_first_then_lexically() {
    let mut paths: Vec<String> = ["/b/c", "/z", "/a/b/c", "/a", "/b/a"]
        .iter()
        .map(|path| (*path).to_string())
        .collect();
    sort_paths(&mut paths);
    assert_eq!(paths, ["/a", "/z", "/b/a", "/b/c", "/a/b/c"]);
}

#[test]
fn pattern_filter_rejects_a_root_with_a_control_character() {
    let pattern = crate::WritePattern::parse("src/lib.rs").expect("valid pattern");
    assert_eq!(
        crate::seatbelt::profile::rules::pattern_filter("/ws\u{1}", &pattern),
        Err(Rejected),
        "an invalid root is rejected even when the pattern is valid"
    );
    assert!(crate::seatbelt::profile::rules::pattern_filter("/ws", &pattern).is_ok());
}
