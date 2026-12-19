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
    assert!(nested.matches("crates/controller/src/tests/a.rs"));
    assert!(!nested.matches("crates/controller/src/tests/sub/a.rs"));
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
    assert!(middle.matches("crates/controller/Cargo.toml"));
    assert!(!middle.matches("crates/controller/sub/Cargo.toml"));
    let literal = pattern("README.md");
    assert!(literal.matches("README.md"));
    assert!(!literal.matches("README.mdx"));
    assert!(!literal.matches("docs/README.md"));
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

#[test]
fn parse_rejects_unicode_line_and_paragraph_separators() {
    for text in ["docs/\u{2028}x", "docs/\u{2029}x", "docs/\u{7f}x"] {
        assert_eq!(
            WritePattern::parse(text).unwrap_err().reason,
            "the pattern contains a control character",
            "{text:?}"
        );
    }
}

#[test]
fn the_workspace_root_is_named_by_the_empty_path_and_a_dot() {
    let any = pattern("**");
    assert!(any.matches(""));
    assert!(any.matches("."));
    assert!(!pattern("docs/**").matches("."));
}

#[test]
fn an_unclean_path_never_matches() {
    let docs = pattern("docs/**");
    for path in [
        "docs//a.md",
        "docs/",
        "docs/./a.md",
        "./docs/a.md",
        "docs/a/..",
    ] {
        assert!(!docs.matches(path), "{path:?}");
    }
    assert!(!pattern("**").matches("a//b"));
}

#[test]
fn a_pattern_displays_as_written() {
    assert_eq!(pattern("crates/*/src/**").to_string(), "crates/*/src/**");
    assert_eq!(format!("<{}>", pattern("README.md")), "<README.md>");
}
