use super::*;
use serde_json::json;
use std::{fs, sync::mpsc, time::Duration};

/// Writes `manifest` as `plugin.json` of a new portable package and returns its directory.
fn portable(manifest: Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("plugin.json"), manifest.to_string()).unwrap();
    dir
}

/// A portable manifest named `meta` with the extra top-level `fields`.
fn manifest_with(fields: Value) -> Value {
    let mut manifest = json!({"$schema": PLUGIN_SCHEMA, "name": "meta"});
    for (key, value) in fields.as_object().unwrap() {
        manifest[key] = value.clone();
    }
    manifest
}

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn stdio(command: &str) -> Value {
    json!({"type": "stdio", "command": command, "args": null, "env": null, "cwd": null,
           "url": null, "headers": null})
}

#[test]
fn valid_name_accepts_lowercase_digits_dots_and_hyphens_up_to_64_bytes() {
    for name in ["a", "a.b-1", "0x", "plugin-2.0", &"a".repeat(64)] {
        assert!(valid_name(name), "{name:?} must be valid");
    }
}

#[test]
fn valid_name_rejects_each_rule_violation() {
    let too_long = "a".repeat(65);
    for name in [
        "",
        too_long.as_str(),
        "aBc",
        "a_b",
        "a b",
        "-ab",
        "ab-",
        ".ab",
        "ab.",
        "a--b",
        "a..b",
    ] {
        assert!(!valid_name(name), "{name:?} must be invalid");
    }
}

#[test]
fn a_fifo_manifest_is_refused_without_waiting_for_a_writer() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("plugin.json");
    nix::unistd::mkfifo(&fifo, Mode::from_bits_truncate(0o600)).unwrap();
    let path = dir.path().to_owned();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || sender.send(discover(&path).map(|p| p.name)).unwrap());
    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok(result) => assert_eq!(result.unwrap_err(), "package file must be regular"),
        Err(_) => {
            // Opening the write end releases the reader that blocks in open(2).
            drop(fs::OpenOptions::new().write(true).open(&fifo));
            panic!("discover blocked on a FIFO manifest");
        }
    }
}

#[test]
fn a_manifest_of_exactly_one_mebibyte_is_read() {
    let mut text = json!({"$schema": PLUGIN_SCHEMA, "name": "sized"}).to_string();
    text.push_str(&" ".repeat((1 << 20) - text.len()));
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("plugin.json"), &text).unwrap();
    assert_eq!(text.len(), 1 << 20);
    assert_eq!(discover(dir.path()).unwrap().name, "sized");
}

#[test]
fn a_manifest_one_byte_over_one_mebibyte_is_refused() {
    let mut text = json!({"$schema": PLUGIN_SCHEMA, "name": "sized"}).to_string();
    text.push_str(&" ".repeat((1 << 20) + 1 - text.len()));
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("plugin.json"), &text).unwrap();
    assert_eq!(
        discover(dir.path()).unwrap_err(),
        "package JSON exceeds 1 MiB"
    );
}

#[test]
fn string_metadata_author_and_keywords_are_accepted() {
    let dir = portable(manifest_with(json!({
        "description": "Fictitious metadata",
        "homepage": "https://example.invalid/meta",
        "repository": "https://example.invalid/meta.git",
        "license": "MIT",
        "author": {"name": "Example Author", "email": "author@example.invalid",
                   "url": "https://example.invalid"},
        "keywords": ["review", "example"]
    })));
    let package = discover(dir.path()).unwrap();
    assert_eq!(package.name, "meta");
    assert_eq!(package.diagnostics, Vec::<String>::new());
}

#[test]
fn non_string_metadata_fields_are_refused() {
    for field in ["description", "homepage", "repository", "license"] {
        let dir = portable(manifest_with(json!({ field: 1 })));
        assert_eq!(
            discover(dir.path()).unwrap_err(),
            format!("{field} must be a string")
        );
    }
}

#[test]
fn author_with_unknown_key_or_non_string_value_is_refused() {
    for author in [
        json!({"nickname": "Example"}),
        json!({"name": 1}),
        json!({"name": "Example", "email": null}),
    ] {
        let dir = portable(manifest_with(json!({ "author": author })));
        assert_eq!(discover(dir.path()).unwrap_err(), "invalid author metadata");
    }
}

#[test]
fn keywords_that_are_not_a_string_array_are_refused() {
    for keywords in [json!(["review", 1]), json!("review")] {
        let dir = portable(manifest_with(json!({ "keywords": keywords })));
        assert_eq!(
            discover(dir.path()).unwrap_err(),
            "keywords must be a string array"
        );
    }
}

#[test]
fn host_component_diagnostic_needs_a_host_namespace_and_a_host_component() {
    let dir = portable(manifest_with(json!({"extensions": {
        "com.anthropic": {"displayName": "Meta"},
        "org.example": {"hooks": {}}
    }})));
    assert_eq!(
        discover(dir.path()).unwrap().diagnostics,
        Vec::<String>::new()
    );

    let dir = portable(manifest_with(
        json!({"extensions": {"com.openai": {"apps": {}}}}),
    ));
    assert_eq!(
        discover(dir.path()).unwrap().diagnostics,
        ["unsupported host components in com.openai; only portable Skills/MCP load"]
    );
}

#[test]
fn portable_package_ignores_legacy_mcp_json() {
    let dir = portable(manifest_with(json!({})));
    write(
        dir.path(),
        ".mcp.json",
        &json!({"mcpServers": {"legacy": {"command": "sh"}}}).to_string(),
    );
    let package = discover(dir.path()).unwrap();
    assert_eq!(package.servers.len(), 0);
    assert_eq!(package.diagnostics, Vec::<String>::new());
}

/// A legacy package with the manifest at `manifest`, custom skill and MCP paths,
/// and the default `skills/` directory and `.mcp.json` file as well.
fn legacy(manifest: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        manifest,
        &json!({"name": "legacy", "skills": "custom", "mcpServers": "servers.json"}).to_string(),
    );
    let skill = "---\nname: example\ndescription: Example skill\n---\nBody.\n";
    write(root, "skills/a/SKILL.md", skill);
    write(root, "custom/b/SKILL.md", skill);
    write(
        root,
        ".mcp.json",
        &json!({"mcpServers": {"first": {"command": "default-first"}}}).to_string(),
    );
    write(
        root,
        "servers.json",
        &json!({"mcpServers": {
            "first": {"command": "custom-first"},
            "second": {"command": "custom-second"}
        }})
        .to_string(),
    );
    dir
}

#[test]
fn claude_package_adds_default_skills_and_mcp_paths_to_custom_ones() {
    let dir = legacy(".claude-plugin/plugin.json");
    let package = discover(dir.path()).unwrap();
    assert_eq!(package.format, "claude");
    assert_eq!(
        package.skills,
        [PathBuf::from("custom/b"), PathBuf::from("skills/a")]
    );
    assert_eq!(
        serde_json::to_value(&package.servers).unwrap(),
        json!([
            ["first", stdio("default-first")],
            ["second", stdio("custom-second")]
        ])
    );
    assert_eq!(
        package.diagnostics,
        ["invalid or duplicate MCP server \"first\""]
    );
}

#[test]
fn codex_package_uses_only_its_custom_skills_and_mcp_paths() {
    let dir = legacy(".codex-plugin/plugin.json");
    let package = discover(dir.path()).unwrap();
    assert_eq!(package.format, "codex");
    assert_eq!(package.skills, [PathBuf::from("custom/b")]);
    assert_eq!(
        serde_json::to_value(&package.servers).unwrap(),
        json!([
            ["first", stdio("custom-first")],
            ["second", stdio("custom-second")]
        ])
    );
    assert_eq!(package.diagnostics, Vec::<String>::new());
}

#[test]
fn server_names_must_be_non_empty_short_and_free_of_control_characters() {
    let dir = portable(manifest_with(json!({})));
    let server = json!({"type": "stdio", "command": "sh"});
    let (long_ok, too_long) = ("x".repeat(128), "x".repeat(129));
    let mut servers = serde_json::Map::new();
    for name in ["", "a\u{1}b", "ok", &long_ok, &too_long] {
        servers.insert(name.to_owned(), server.clone());
    }
    write(
        dir.path(),
        "mcp.json",
        &json!({"$schema": MCP_SCHEMA, "mcpServers": servers}).to_string(),
    );
    let package = discover(dir.path()).unwrap();
    let names: Vec<&str> = package.servers.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["ok", long_ok.as_str()]);
    assert_eq!(
        package.diagnostics,
        [
            "invalid or duplicate MCP server \"\"".to_owned(),
            "invalid or duplicate MCP server \"a\\u{1}b\"".to_owned(),
            format!("invalid or duplicate MCP server \"{too_long}\""),
        ]
    );
}
