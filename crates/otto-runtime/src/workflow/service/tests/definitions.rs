//! Definition parsing and write-coordination validation.

use super::*;

#[test]
fn definition_accepts_a_bounded_dag() {
    let definition = parse_definition(
        "review-change",
        br#"
version = 1
description = "Review a change"

[[steps]]
id = "research"
agent = "researcher"
prompt = "Collect evidence"

[[steps]]
id = "review"
agent = "reviewer"
prompt = "Review it"
needs = ["research"]

[[steps]]
id = "approve"
kind = "approval"
prompt = "Ship it?"
needs = ["review"]
"#,
        &|name| matches!(name, "researcher" | "reviewer"),
    )
    .expect("definition");

    assert_eq!(definition.name, "review-change");
    assert_eq!(definition.steps[0].kind, StepKind::Agent);
    assert_eq!(definition.steps[2].kind, StepKind::Approval);
    assert_eq!(definition.steps[2].needs, ["review"]);
    assert_eq!(definition.hash.len(), 64);
}

#[test]
fn write_coordination_rejects_parallel_global_writers() {
    let mut definition = definition(
        br#"
version = 1
[[steps]]
id = "left"
agent = "left"
prompt = "left"
[[steps]]
id = "right"
agent = "right"
prompt = "right"
"#,
    );
    definition.agents = vec![
        agent_snapshot(
            "left",
            Some(&["read", "edit"]),
            SnapshotWritePolicy::SingleWriter,
            &[],
        ),
        agent_snapshot(
            "right",
            Some(&["write"]),
            SnapshotWritePolicy::SingleWriter,
            &[],
        ),
    ];

    let error = validate_write_coordination(&definition).expect_err("parallel writers fail");

    assert!(error.message().contains("may run concurrently"), "{error}");
}

#[test]
fn write_coordination_allows_readonly_parallel_and_serial_writers() {
    let mut serial = definition(
        br#"
version = 1
[[steps]]
id = "left"
agent = "left"
prompt = "left"
[[steps]]
id = "right"
agent = "right"
prompt = "right"
needs = ["left"]
[[steps]]
id = "plan"
agent = "planner"
prompt = "plan"
"#,
    );
    serial.agents = vec![
        agent_snapshot(
            "left",
            Some(&["edit"]),
            SnapshotWritePolicy::SingleWriter,
            &[],
        ),
        agent_snapshot(
            "right",
            Some(&["write"]),
            SnapshotWritePolicy::SingleWriter,
            &[],
        ),
        agent_snapshot(
            "planner",
            Some(&["read", "edit"]),
            SnapshotWritePolicy::ProposeOnly,
            &[],
        ),
    ];

    validate_write_coordination(&serial).expect("serial writers and propose-only planner are ok");
}

#[test]
fn write_coordination_allows_disjoint_owned_paths() {
    let mut definition = definition(
        br#"
version = 1
[[steps]]
id = "core"
agent = "core"
prompt = "core"
[[steps]]
id = "docs"
agent = "docs"
prompt = "docs"
"#,
    );
    definition.agents = vec![
        agent_snapshot(
            "core",
            Some(&["edit"]),
            SnapshotWritePolicy::OwnedPaths,
            &["crates/otto-core/**"],
        ),
        agent_snapshot(
            "docs",
            Some(&["write"]),
            SnapshotWritePolicy::OwnedPaths,
            &["docs/**"],
        ),
    ];

    validate_write_coordination(&definition).expect("disjoint owned paths are ok");
}

#[test]
fn write_coordination_rejects_overlapping_owned_paths() {
    let mut definition = definition(
        br#"
version = 1
[[steps]]
id = "a"
agent = "a"
prompt = "a"
[[steps]]
id = "b"
agent = "b"
prompt = "b"
"#,
    );
    definition.agents = vec![
        agent_snapshot(
            "a",
            Some(&["edit"]),
            SnapshotWritePolicy::OwnedPaths,
            &["crates/otto-runtime/**"],
        ),
        agent_snapshot(
            "b",
            Some(&["write"]),
            SnapshotWritePolicy::OwnedPaths,
            &["crates/otto-runtime/src/**"],
        ),
    ];

    let error = validate_write_coordination(&definition).expect_err("overlap fails");

    assert!(error.message().contains("may run concurrently"), "{error}");
}

#[test]
fn definition_accepts_handoff_to_a_known_agent() {
    let definition = parse_definition(
        "handoff-change",
        br#"
version = 1
[[steps]]
id = "research"
agent = "researcher"
prompt = "Collect evidence"
[[steps]]
id = "review"
kind = "handoff"
agent = "reviewer"
prompt = "Take over and review it"
needs = ["research"]
"#,
        &|name| matches!(name, "researcher" | "reviewer"),
    )
    .expect("definition");

    assert_eq!(definition.steps[1].kind, StepKind::Handoff);
    assert_eq!(definition.steps[1].agent, "reviewer");
    assert_eq!(definition.steps[1].needs, ["research"]);
}

#[test]
fn definition_rejects_a_root_handoff() {
    let error = parse_definition(
        "handoff",
        br#"
version = 1
[[steps]]
id = "review"
kind = "handoff"
agent = "reviewer"
prompt = "Take over"
"#,
        &|_| true,
    )
    .expect_err("root handoff");

    assert_eq!(
        error.message(),
        "workflow handoff handoff step \"review\" requires a dependency"
    );
}

#[test]
fn definition_rejects_cycles_before_execution() {
    let error = parse_definition(
        "cycle",
        br#"
version = 1
[[steps]]
id = "one"
agent = "worker"
prompt = "one"
needs = ["two"]
[[steps]]
id = "two"
agent = "worker"
prompt = "two"
needs = ["one"]
"#,
        &|_| true,
    )
    .expect_err("cycle");

    assert_eq!(
        error.message(),
        "workflow cycle contains a dependency cycle"
    );
}

#[test]
fn definition_read_refuses_a_symlink() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("directory");
    let source = directory.path().join("source.toml");
    let link = directory.path().join("link.toml");
    std::fs::write(&source, "version = 1").expect("write");
    symlink(&source, &link).expect("symlink");
    assert!(read_definition_file(&link).is_err());
}

const TWO_ROOTS: &[u8] = br#"version = 1
[[steps]]
id = "a"
agent = "worker"
prompt = "a"
[[steps]]
id = "b"
agent = "worker"
prompt = "b"
"#;

/// A handoff step runs an agent like an agent step, so it is a writer too.
#[test]
fn a_concurrent_handoff_writer_is_rejected() {
    let mut definition = definition(
        br#"version = 1
[[steps]]
id = "research"
agent = "researcher"
prompt = "r"
[[steps]]
id = "review"
kind = "handoff"
agent = "reviewer"
prompt = "v"
needs = ["research"]
[[steps]]
id = "fix"
agent = "fixer"
prompt = "f"
needs = ["research"]
"#,
    );
    definition.agents = vec![
        agent_snapshot(
            "researcher",
            Some(&["read"]),
            SnapshotWritePolicy::ReadOnly,
            &[],
        ),
        agent_snapshot(
            "reviewer",
            Some(&["read", "write"]),
            SnapshotWritePolicy::SingleWriter,
            &[],
        ),
        agent_snapshot(
            "fixer",
            Some(&["read", "write"]),
            SnapshotWritePolicy::SingleWriter,
            &[],
        ),
    ];
    let error = validate_write_coordination(&definition)
        .expect_err("a handoff writer and an agent writer that run concurrently were accepted");
    assert!(error.message().contains(r#""review" and "fix""#), "{error}");
}

/// Bash writes the whole workspace for a `single_writer` agent, so two
/// concurrent `single_writer` agents with bash are concurrent writers.
#[test]
fn concurrent_bash_writers_are_rejected() {
    let mut definition = definition(TWO_ROOTS);
    definition.agents = vec![agent_snapshot(
        "worker",
        Some(&["read", "bash"]),
        SnapshotWritePolicy::SingleWriter,
        &[],
    )];
    assert!(
        validate_write_coordination(&definition).is_err(),
        "two concurrent single_writer steps with bash were accepted"
    );

    definition.agents = vec![agent_snapshot(
        "worker",
        None,
        SnapshotWritePolicy::SingleWriter,
        &[],
    )];
    assert!(
        validate_write_coordination(&definition).is_err(),
        "an agent without a tools list has bash"
    );
}

/// `read_only` Bash writes only the private directories and `owned_paths`
/// Bash only its patterns, so neither conflicts with a disjoint writer.
#[test]
fn narrowed_bash_agents_run_concurrently_when_their_scopes_are_disjoint() {
    let mut definition = definition(
        br#"version = 1
[[steps]]
id = "review"
agent = "reviewer"
prompt = "r"
[[steps]]
id = "core"
agent = "core"
prompt = "c"
[[steps]]
id = "docs"
kind = "handoff"
agent = "docs"
prompt = "d"
needs = ["review"]
"#,
    );
    definition.agents = vec![
        agent_snapshot("reviewer", None, SnapshotWritePolicy::ReadOnly, &[]),
        agent_snapshot(
            "core",
            Some(&["bash"]),
            SnapshotWritePolicy::OwnedPaths,
            &["crates/otto-core/**"],
        ),
        agent_snapshot(
            "docs",
            Some(&["bash", "write"]),
            SnapshotWritePolicy::OwnedPaths,
            &["docs/*.md"],
        ),
    ];
    validate_write_coordination(&definition).expect("disjoint narrowed writers are accepted");

    definition.agents[2].write_paths = vec!["crates/*/src/**".to_string()];
    let error = validate_write_coordination(&definition).expect_err("overlapping globs");
    assert!(error.message().contains(r#""core" and "docs""#), "{error}");
}

#[test]
fn owned_path_overlap_follows_segment_glob_semantics() {
    let mut definition = definition(TWO_ROOTS);
    definition.agents = vec![agent_snapshot(
        "worker",
        Some(&["write"]),
        SnapshotWritePolicy::OwnedPaths,
        &["docs/*.md"],
    )];
    // One agent in two concurrent steps always overlaps with itself.
    assert!(validate_write_coordination(&definition).is_err());

    let mut definition = definition_with_two_agents();
    definition.agents[0].write_paths = vec!["docs/*.md".to_string()];
    definition.agents[1].write_paths = vec!["docs/sub/*.md".to_string()];
    validate_write_coordination(&definition).expect("`*` stays within one segment");
    definition.agents[1].write_paths = vec!["docs/**".to_string()];
    assert!(validate_write_coordination(&definition).is_err());
    definition.agents[1].write_paths = vec!["../docs/**".to_string()];
    let error = validate_write_coordination(&definition).expect_err("invalid stored pattern");
    assert!(error.message().contains("write path pattern"), "{error}");
}

fn definition_with_two_agents() -> Definition {
    let mut definition = definition(
        br#"version = 1
[[steps]]
id = "a"
agent = "a"
prompt = "a"
[[steps]]
id = "b"
agent = "b"
prompt = "b"
"#,
    );
    definition.agents = ["a", "b"]
        .into_iter()
        .map(|name| agent_snapshot(name, Some(&["write"]), SnapshotWritePolicy::OwnedPaths, &[]))
        .collect();
    definition
}
