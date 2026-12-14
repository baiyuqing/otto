//! Tests for the write section of each write scope.

use super::*;
use crate::{WritePattern, WriteScope};

fn patterns(texts: &[&str]) -> WriteScope {
    WriteScope::Paths(
        texts
            .iter()
            .map(|text| WritePattern::parse(text).expect("pattern"))
            .collect(),
    )
}

/// The `(allow file-write* ...)` form of the write section.
fn write_allow(profile: &str) -> &str {
    let section = section(profile, "WRITE");
    let start = section.find("(allow file-write*").expect("write allow");
    let end = section[start..].find("\n)\n").expect("write allow end") + start;
    &section[start..end]
}

fn private_filters(fixture: &Fixture) -> [String; 2] {
    [
        filter(
            "subpath",
            &fixture.directory(&fixture.options.directories.temp),
        ),
        filter(
            "subpath",
            &fixture.directory(&fixture.options.directories.cache),
        ),
    ]
}

#[test]
fn private_only_allows_only_the_private_directories_and_keeps_every_deny() {
    let mut fixture = new_fixture();
    let sibling = make_directory(&join(&fixture.base, "sibling-worktree"));
    fixture.options.workspaces = vec![fixture.options.workspace.clone(), sibling.clone()];
    let workspace_profile = fixture.render();
    fixture.options.write_scope = WriteScope::PrivateOnly;
    let profile = fixture.render();

    let allow = write_allow(&profile);
    for private in private_filters(&fixture) {
        assert!(allow.contains(&private), "{allow}");
    }
    assert_eq!(count(allow, "\n  ("), 2, "{allow}");
    for root in [&fixture.options.workspace, &sibling] {
        assert!(!allow.contains(&quote(root)), "{allow}");
        let config = join(root, ".git/config");
        assert!(
            section(&profile, "WRITE").contains(&filter("literal", &config)),
            "the protected Git paths of {} are no longer denied",
            base_name(root)
        );
    }
    assert_eq!(
        section(&profile, "READ-DENY"),
        section(&workspace_profile, "READ-DENY")
    );
    assert_eq!(
        section(&profile, "READ-ALLOW"),
        section(&workspace_profile, "READ-ALLOW")
    );
    assert_eq!(
        section(&profile, "NETWORK"),
        section(&workspace_profile, "NETWORK")
    );
}

#[test]
fn owned_paths_render_exactly_their_patterns_under_the_selected_workspace() {
    let mut fixture = new_fixture();
    let sibling = make_directory(&join(&fixture.base, "sibling-worktree"));
    fixture.options.workspaces = vec![fixture.options.workspace.clone(), sibling.clone()];
    fixture.options.write_scope = patterns(&[
        "docs/**",
        "README.md",
        "docs/*.md",
        "crates/**/tests/*.rs",
        "**",
    ]);
    let profile = fixture.render();
    let allow = write_allow(&profile);
    let workspace = fixture.options.workspace.clone();
    let escaped = regex_escape(&workspace);

    for private in private_filters(&fixture) {
        assert!(allow.contains(&private), "{allow}");
    }
    for expected in [
        filter("subpath", &join(&workspace, "docs")),
        filter("literal", &join(&workspace, "README.md")),
        format!("(regex #\"^{escaped}/docs/[^/]*\\.md$\")"),
        format!("(regex #\"^{escaped}/crates(/[^/]+)*/tests/[^/]*\\.rs$\")"),
        filter("subpath", &workspace),
    ] {
        assert!(
            allow.contains(&expected),
            "{expected} missing from:\n{allow}"
        );
    }
    assert_eq!(count(allow, "\n  ("), 7, "{allow}");
    assert!(!allow.contains(&quote(&sibling)), "{allow}");
    assert!(!allow.contains(&regex_escape(&sibling)), "{allow}");
    assert!(
        section(&profile, "WRITE").contains(&filter("literal", &join(&workspace, ".git/config"))),
        "the protected Git paths are no longer denied"
    );
}

#[test]
fn pattern_text_and_workspace_text_are_escaped_in_a_regex() {
    let mut fixture = new_fixture();
    let workspace = make_directory(&join(&fixture.base, "work.space (1) [x] ^$|+?{}"));
    fixture.options.workspace = workspace.clone();
    fixture.options.workspaces = vec![workspace.clone()];
    fixture.options.write_scope = patterns(&["a.b(c)/*[x]\"q.md"]);
    let profile = fixture.render();
    let allow = write_allow(&profile);
    let expected = format!(
        "(regex #\"^{}/a\\.b\\(c\\)/[^/]*\\[x\\]\\\"q\\.md$\")",
        regex_escape(&workspace)
    );
    assert!(
        allow.contains(&expected),
        "{expected} missing from:\n{allow}"
    );
    assert!(
        regex_escape(&workspace).contains("\\(1\\) \\[x\\] \\^\\$\\|\\+\\?\\{\\}"),
        "{}",
        regex_escape(&workspace)
    );
}

#[test]
fn an_empty_path_list_allows_only_the_private_directories() {
    let mut fixture = new_fixture();
    fixture.options.write_scope = WriteScope::Paths(Vec::new());
    let profile = fixture.render();
    let allow = write_allow(&profile);
    assert_eq!(count(allow, "\n  ("), 2, "{allow}");
    assert!(
        !allow.contains(&quote(&fixture.options.workspace)),
        "{allow}"
    );
}

#[test]
fn workspace_and_directory_adds_one_writable_subpath_and_keeps_every_deny() {
    let mut fixture = new_fixture();
    let workspace_profile = fixture.render();
    let extra = make_directory(&join(&fixture.base, "extra-grant"));
    assert!(
        !write_allow(&workspace_profile).contains(&quote(&extra)),
        "the default profile must not mention the extra directory"
    );
    let workspace_allow_count = count(write_allow(&workspace_profile), "\n  (");

    fixture.options.write_scope = WriteScope::WorkspaceAnd(std::path::PathBuf::from(&extra));
    let profile = fixture.render();
    let allow = write_allow(&profile);
    assert!(allow.contains(&filter("subpath", &extra)), "{allow}");
    // Seatbelt applies the last matching rule, so no deny may follow the
    // grant for the extra directory: the deny form lists workspace paths only.
    let write = section(&profile, "WRITE");
    let deny = &write[write.find("(deny file-write*").expect("write deny")..];
    assert!(!deny.contains(&quote(&extra)), "{deny}");
    assert!(write.find(&filter("subpath", &extra)) < write.find("(deny file-write*"));
    assert_eq!(count(allow, "\n  ("), workspace_allow_count + 1, "{allow}");
    assert!(allow.contains(&filter("subpath", &fixture.options.workspace)));
    for private in private_filters(&fixture) {
        assert!(allow.contains(&private), "{allow}");
    }
    assert_eq!(
        section(&profile, "WRITE").replace(&format!("  {}\n", filter("subpath", &extra)), ""),
        section(&workspace_profile, "WRITE").to_string(),
        "only the extra subpath differs in the write section"
    );
}
