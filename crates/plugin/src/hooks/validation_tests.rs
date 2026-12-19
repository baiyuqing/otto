//! Synchronous checks of the hook runtime: the session guard, command, matcher and
//! component validation, source fingerprints, matcher patterns and the memory
//! directory error mapping.
use super::memory_storage::{Failure, ensure_workspace_memory};
use super::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

fn guard(closed: bool, managed: bool) -> Arc<SessionGuard> {
    let token = CancellationToken::new();
    if closed {
        token.cancel();
    }
    let lease: otto_session::failover::LeaseSource = Arc::new(|| None);
    session_guard(lease, PathBuf::from("/workspace"), token, managed)
}

#[test]
fn a_closed_session_refuses_every_event_except_an_unmanaged_session_end() {
    let ended = Err("session ownership ended".to_string());
    for managed in [false, true] {
        for event in ["session_end", "before_tool"] {
            assert_eq!(guard(false, managed).before(event), Ok(()), "{event}");
        }
    }
    assert_eq!(guard(true, false).before("session_end"), Ok(()));
    assert_eq!(guard(true, false).before("before_tool"), ended);
    assert_eq!(guard(true, true).before("session_end"), ended);
    assert_eq!(guard(true, true).before("before_tool"), ended);
}

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

#[test]
fn a_command_needs_a_nonempty_argv_without_nul_and_a_timeout_up_to_300_seconds() {
    let argv_error = Err("extension command requires a nonempty argv".to_string());
    assert_eq!(validate_command(&[], ""), argv_error);
    assert_eq!(validate_command(&argv(&[""]), ""), argv_error);
    assert_eq!(
        validate_command(&argv(&["/bin/sh", "a\0b"]), ""),
        argv_error
    );
    let command = argv(&["/bin/true"]);
    assert_eq!(validate_command(&command, ""), Ok(Duration::from_secs(10)));
    assert_eq!(
        validate_command(&command, "300s"),
        Ok(Duration::from_secs(300))
    );
    assert_eq!(
        validate_command(&command, "250ms"),
        Ok(Duration::from_millis(250))
    );
    let range_error = Err("extension timeout must be positive and at most 300 seconds".to_string());
    assert_eq!(validate_command(&command, "301s"), range_error);
    assert_eq!(validate_command(&command, "0s"), range_error);
    assert_eq!(
        validate_command(&command, "-1s"),
        Err("extension timeout must be positive".to_string())
    );
}

fn matcher_hook(matcher: &str) -> Hook {
    Hook {
        command: argv(&["/bin/true"]),
        timeout: String::new(),
        matcher: vec![matcher.into()],
        lua: None,
    }
}

#[test]
fn a_matcher_is_an_exact_name_or_one_wildcard_of_at_most_64_bytes() {
    let invalid = Err("invalid hook matcher; use an exact name or one wildcard".to_string());
    for matcher in ["write", "mcp__demo__*", "a-b_c*", &"a".repeat(64)] {
        assert_eq!(
            validate_matcher("before_tool", &matcher_hook(matcher)),
            Ok(()),
            "{matcher}"
        );
    }
    for matcher in ["", "a*b*", "a.b", "a b", &"a".repeat(65)] {
        assert_eq!(
            validate_matcher("after_tool", &matcher_hook(matcher)),
            invalid,
            "{matcher}"
        );
    }
    assert_eq!(
        validate_matcher("turn_end", &matcher_hook("write")),
        Err("hook matcher is only supported for tool events".to_string())
    );
}

fn components_with_tools(tools: Value) -> Components {
    serde_json::from_value(json!({"version": 1, "tools": tools})).unwrap()
}

fn tool(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "input_schema": input_schema,
        "command": ["/bin/true"]
    })
}

#[test]
fn tool_names_descriptions_and_schemas_are_bounded_and_unique() {
    // `plugin__example__` is 17 bytes, so a 47-byte tool name makes a 64-byte complete name.
    let longest_name = "a".repeat(47);
    let longest_description = "d".repeat(1024);
    for valid in [
        tool("echo", "Echo the value", json!({"type": "object"})),
        tool("a-1_b", "Echo", json!({})),
        tool(&longest_name, "Echo", json!({"type": "object"})),
        tool("echo", &longest_description, json!({"type": "object"})),
    ] {
        assert_eq!(
            validate_components("example", &components_with_tools(json!([valid.clone()]))),
            Ok(()),
            "{valid}"
        );
    }
    let invalid = Err("invalid or duplicate extension tool".to_string());
    let object = json!({"type": "object"});
    for tools in [
        json!([tool("", "Echo", object.clone())]),
        json!([tool("Echo", "Echo", object.clone())]),
        json!([tool("echo.v2", "Echo", object.clone())]),
        json!([tool(&"a".repeat(48), "Echo", object.clone())]),
        json!([tool("echo", " \n", object.clone())]),
        json!([tool("echo", &"d".repeat(1025), object.clone())]),
        json!([tool("echo", "Echo", json!(true))]),
        json!([
            tool("echo", "Echo", object.clone()),
            tool("echo", "Echo again", object.clone())
        ]),
    ] {
        assert_eq!(
            validate_components("example", &components_with_tools(tools.clone())),
            invalid,
            "{tools}"
        );
    }
}

fn workspace() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

#[test]
fn a_source_fingerprint_is_the_sha256_hex_of_at_most_1_mib() {
    let (_guard, root) = workspace();
    let source = root.join("hook.sh");
    fs::write(&source, "abc").unwrap();
    assert_eq!(
        fingerprint_file(&root, &source),
        Ok("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_string())
    );
    let largest = vec![b'a'; MAX_INPUT];
    fs::write(&source, &largest).unwrap();
    assert_eq!(
        fingerprint_file(&root, &source),
        Ok(hex::encode(Sha256::digest(&largest)))
    );
    fs::write(&source, vec![b'a'; MAX_INPUT + 1]).unwrap();
    assert_eq!(
        fingerprint_file(&root, &source),
        Err("hook source exceeds 1 MiB".to_string())
    );
    let link = root.join("link.sh");
    symlink(&source, &link).unwrap();
    assert_eq!(
        fingerprint_file(&root, &link),
        Err("hook source must not be a symlink".to_string())
    );
}

#[test]
fn a_pattern_matches_an_exact_name_or_a_prefix_and_suffix_that_do_not_overlap() {
    for (pattern, name) in [
        ("write", "write"),
        ("mcp__*", "mcp__read"),
        ("*_read", "mcp_read"),
        ("a*a", "aa"),
        ("ab*ba", "abba"),
        ("*", ""),
    ] {
        assert!(matches(pattern, name), "{pattern} {name}");
    }
    for (pattern, name) in [
        ("write", "read"),
        ("write", "writes"),
        ("mcp__*", "other"),
        ("mcp__*_read", "other_read"),
        ("mcp__*_read", "mcp__write"),
        ("a*b", "axxx"),
        ("a*a", "a"),
        ("ab*ba", "aba"),
        ("a*b*c", "abc"),
    ] {
        assert!(!matches(pattern, name), "{pattern} {name}");
    }
}

#[test]
fn a_directory_that_cannot_be_created_is_an_io_failure_not_a_refusal() {
    let (_guard, base) = workspace();
    fs::set_permissions(&base, fs::Permissions::from_mode(0o500)).unwrap();
    let result = ensure_workspace_memory(&base);
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result, Err(Failure::Io));
    assert!(!base.join(".otto").exists());
}
