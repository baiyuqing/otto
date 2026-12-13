//! Source guard for the fault-injection module boundary.
//!
//! `otto_assembly::faults` exists only under `cfg(test)` or the `fault-injection`
//! feature, and the `otto-faults` crate is linked only through that feature
//! and dev-dependencies. Production code of every workspace member must
//! reference neither, and `otto_assembly::faults` must not depend on frontends,
//! on `otto-controller` or on the assembly modules. `fixtures` of `otto-assembly` and
//! of `otto-controller` (`cfg(test)` or the `test-support` feature, which
//! implies `fault-injection` in `otto-assembly`) are the other test-only
//! modules and may reference them. The same upward rule for the code in
//! `otto-faults` is enforced by Cargo: that crate cannot depend on
//! `otto-assembly` or `otto-controller`.

mod source_scan;

use std::path::{Path, PathBuf};

use source_scan::{non_test, sources};

/// Crates with test-only modules, and those modules, which are compiled only
/// for tests or a test feature; see `src/lib.rs` of each crate.
const TEST_ONLY: &[(&str, &[&str])] = &[
    ("otto-assembly", &["faults", "fixtures"]),
    ("otto-controller", &["fixtures"]),
];

/// Modules that `otto_assembly::faults` must not use: the frontends, the
/// provider and tool crates, and the other modules of `otto-assembly`.
const UPWARD: &[&str] = &[
    "cli",
    "tui",
    "acp",
    "server",
    "client",
    "provider",
    "tool",
    "approval_review",
    "boundary",
    "builder",
    "mailbox_updates",
    "prompt",
    "sandbox_runtime",
    "sandbox_switch",
    "session_resources",
    "sidecar_mailbox",
    "startup",
    "storage",
    "task_control",
    "wiring",
    "workspace_context",
];

/// The workspace root: the nearest ancestor of this crate whose `Cargo.toml`
/// has a `[workspace]` table. It does not assume a fixed directory depth.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| {
            std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|text| {
                text.parse::<toml::Table>()
                    .is_ok_and(|t| t.contains_key("workspace"))
            })
        })
        .expect("workspace root above the crate")
        .to_path_buf()
}

/// Member directories from `[workspace] members` of the root `Cargo.toml`.
fn workspace_members(root: &Path) -> Vec<PathBuf> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).expect("read root Cargo.toml");
    let manifest: toml::Table = manifest.parse().expect("parse root Cargo.toml");
    manifest["workspace"]["members"]
        .as_array()
        .expect("workspace.members is an array")
        .iter()
        .map(|member| root.join(member.as_str().expect("member is a string")))
        .collect()
}

fn code(source: &str) -> String {
    non_test(source)
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `src/lib.rs` of `otto-assembly` declares the module and the test-only modules may
/// use it; no other production file names it. `relative` is the path under
/// the `src` of `krate`; only `otto-assembly` and `otto-controller` have test-only modules.
fn production_violations(krate: &str, relative: &Path, source: &str) -> Vec<String> {
    let test_only = TEST_ONLY
        .iter()
        .find(|(name, _)| *name == krate)
        .map(|(_, modules)| *modules);
    if let Some(modules) = test_only
        && (relative == Path::new("lib.rs")
            || modules.iter().any(|module| relative.starts_with(module)))
    {
        return Vec::new();
    }
    let source = code(source);
    if source.contains("crate::faults")
        || source.contains("otto_assembly::faults")
        || source.contains("otto_faults")
    {
        vec!["production code references `faults` or `otto_faults`".into()]
    } else {
        Vec::new()
    }
}

fn faults_violations(source: &str) -> Vec<String> {
    let source = code(source);
    UPWARD
        .iter()
        .filter(|module| source.contains(&format!("crate::{module}::")))
        .map(|module| format!("depends on `{module}`"))
        .collect()
}

#[test]
fn production_code_does_not_reference_faults() {
    let root = workspace_root();
    let members = workspace_members(&root);
    let mut offenders = Vec::new();
    let mut scanned = 0;
    for member in &members {
        // The directory name is the package name without the `otto-` prefix.
        let name = format!("otto-{}", member.file_name().unwrap().to_string_lossy());
        // `otto-faults` is the test-support crate itself.
        if name == "otto-faults" {
            continue;
        }
        let src = member.join("src");
        assert!(
            src.is_dir(),
            "workspace member {member:?} has no src directory"
        );
        scanned += 1;
        for path in sources(&src) {
            let relative = path.strip_prefix(&src).unwrap();
            let body = std::fs::read_to_string(&path).expect("read source");
            for problem in production_violations(&name, relative, &body) {
                offenders.push(format!("{}: {problem}", path.display()));
            }
        }
    }
    // Every member except `otto-faults` is scanned; none is skipped silently.
    assert_eq!(
        scanned,
        members.len() - 1,
        "scanned {scanned} of {} workspace members except otto-faults",
        members.len()
    );
    assert!(
        offenders.is_empty(),
        "fault injection is test-only; move the use under #[cfg(test)]:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn faults_do_not_depend_on_upper_layers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assembly/src/faults");
    let mut offenders = Vec::new();
    for path in sources(&root) {
        let body = std::fs::read_to_string(&path).expect("read faults source");
        for problem in faults_violations(&body) {
            offenders.push(format!("{}: {problem}", path.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "faults is a leaf module:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn fixtures_prove_forbidden_edges_are_detected() {
    let file = Path::new("auth/token.rs");
    let check = |source: &str| production_violations("otto-assembly", file, source);
    assert!(!check("use crate::faults::mcp;").is_empty());
    assert!(!check("use otto_faults::http;").is_empty());
    assert!(!check("let _ = otto_faults::FaultPlan::new();").is_empty());
    assert!(check("// otto_faults::http").is_empty());
    assert!(check("pub mod faults;").is_empty());
    assert!(
        production_violations("otto-assembly", Path::new("lib.rs"), "pub mod faults;").is_empty()
    );
    assert!(
        production_violations(
            "otto-assembly",
            Path::new("fixtures/scripted_provider.rs"),
            "use otto_faults::http;"
        )
        .is_empty()
    );
    assert!(
        production_violations(
            "otto-assembly",
            Path::new("faults/mcp.rs"),
            "use otto_faults::Fault;"
        )
        .is_empty()
    );
    assert!(
        production_violations(
            "otto-controller",
            Path::new("fixtures/runtime_session.rs"),
            "use otto_faults::http;"
        )
        .is_empty()
    );
    // `faults` exists only in `otto-assembly`.
    assert!(
        !production_violations(
            "otto-controller",
            Path::new("faults/mcp.rs"),
            "use otto_faults::Fault;"
        )
        .is_empty()
    );
    // Only `otto-assembly` and `otto-controller` have test-only modules; another crate's `src/lib.rs` has none.
    assert!(
        !production_violations(
            "otto-http-server",
            Path::new("lib.rs"),
            "use otto_assembly::faults::mcp;"
        )
        .is_empty()
    );
    assert!(
        !production_violations(
            "otto-cli",
            Path::new("fixtures/a.rs"),
            "use otto_faults::http;"
        )
        .is_empty()
    );
    assert!(check("use otto_config::resolve::SessionDefaults::x;").is_empty());
    assert!(!faults_violations("use crate::provider::Client;").is_empty());
    assert!(faults_violations("use std::net::TcpListener;").is_empty());
}
