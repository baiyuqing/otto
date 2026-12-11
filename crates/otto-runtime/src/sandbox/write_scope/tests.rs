use super::*;

fn pattern(text: &str) -> WritePattern {
    WritePattern::parse(text).unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn parse_rejects_patterns_that_could_leave_the_workspace_or_are_ambiguous() {
    for text in [
        "",
        "/etc/**",
        "docs/../crates/**",
        "../outside",
        "./docs/**",
        "docs/./a.md",
        "docs//a.md",
        "docs/",
        "docs\\a.md",
        "docs/a**b",
        "docs/***",
        "docs/\u{0}x",
        "docs/\nx",
    ] {
        assert!(WritePattern::parse(text).is_err(), "{text:?} was accepted");
    }
    for text in ["docs/**", "**", "docs/*.md", "crates/*/src/**", "a..b/c"] {
        assert_eq!(pattern(text).as_str(), text);
    }
}

#[test]
fn any_depth_matches_whole_segments_including_none() {
    let docs = pattern("docs/**");
    for path in ["docs", "docs/a.md", "docs/a/b/c.md"] {
        assert!(docs.matches(path), "{path}");
    }
    for path in ["docsx/a.md", "crates/docs/a.md", "", "docs/../crates/x"] {
        assert!(!docs.matches(path), "{path}");
    }
    let nested = pattern("crates/**/tests/*.rs");
    assert!(nested.matches("crates/tests/a.rs"));
    assert!(nested.matches("crates/otto-runtime/src/tests/a.rs"));
    assert!(!nested.matches("crates/otto-runtime/src/tests/sub/a.rs"));
    assert!(pattern("**").matches("any/depth/file"));
}

#[test]
fn a_star_matches_within_one_segment_only() {
    let markdown = pattern("docs/*.md");
    assert!(markdown.matches("docs/a.md"));
    assert!(markdown.matches("docs/.md"));
    assert!(!markdown.matches("docs/a/b.md"));
    assert!(!markdown.matches("docs/a.mdx"));
    assert!(!markdown.matches("docs"));
    let middle = pattern("crates/*/Cargo.toml");
    assert!(middle.matches("crates/otto-runtime/Cargo.toml"));
    assert!(!middle.matches("crates/otto-runtime/sub/Cargo.toml"));
    let literal = pattern("README.md");
    assert!(literal.matches("README.md"));
    assert!(!literal.matches("README.mdx"));
    assert!(!literal.matches("docs/README.md"));
}

#[test]
fn overlap_is_exact_for_segment_globs() {
    let overlapping = [
        ("docs/**", "docs/**"),
        ("docs/**", "docs/*.md"),
        ("crates/otto-runtime/**", "crates/otto-runtime/src/**"),
        ("**", "anything/at/all"),
        ("docs/*.md", "docs/a*"),
        ("**/*.md", "docs/**"),
        ("crates/*/src/**", "crates/otto-runtime/**"),
        ("docs", "docs/**"),
    ];
    for (left, right) in overlapping {
        assert!(pattern(left).overlaps(&pattern(right)), "{left} {right}");
        assert!(pattern(right).overlaps(&pattern(left)), "{right} {left}");
    }
    let disjoint = [
        ("docs/**", "crates/**"),
        ("docs/*.md", "docs/a/b.md"),
        ("docs/*.md", "docs/*.rs"),
        ("crates/otto-core/**", "crates/otto-runtime/**"),
        ("docs/a*", "docs/b*"),
        ("**/x", "**/y"),
    ];
    for (left, right) in disjoint {
        assert!(!pattern(left).overlaps(&pattern(right)), "{left} {right}");
        assert!(!pattern(right).overlaps(&pattern(left)), "{right} {left}");
    }
}

#[test]
fn scopes_permit_only_their_paths() {
    assert!(WriteScope::Workspace.permits("anything"));
    assert!(!WriteScope::PrivateOnly.permits("anything"));
    let owned = WriteScope::Paths(vec![pattern("docs/**")]);
    assert!(owned.permits("docs/a.md"));
    assert!(!owned.permits("crates/a.rs"));
    assert!(!WriteScope::Paths(Vec::new()).permits("docs/a.md"));
}
