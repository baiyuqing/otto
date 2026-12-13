//! Source guard: consumers depend on the `Mailbox` port.
//!
//! Only the places that create the in-memory adapter name `Inbox` outside
//! tests: the runtime composition layer, the task registry that owns the
//! parent and child queues, and the runner's fallback for a task it cannot
//! find. Fix a failure by depending on `otto_core::mailbox::Mailbox`.

mod source_scan;

use std::path::Path;

use source_scan::{non_test, sources};

/// Paths under `src` that may name `Inbox`.
const ALLOWED: &[&str] = &[
    "runtime/",
    "subagent/tasks.rs",
    "subagent/tasks/recovery.rs",
    "subagent/runner.rs",
    "subagent/runner/child_run.rs",
];

/// Whether a production line of `source`, outside line comments, names `Inbox`.
fn names_inbox(source: &str) -> bool {
    non_test(source)
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .any(|line| line.contains("Inbox"))
}

#[test]
fn only_composition_code_names_the_concrete_inbox() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for path in sources(&root) {
        let relative = path
            .strip_prefix(&root)
            .expect("under src")
            .to_string_lossy()
            .replace('\\', "/");
        if ALLOWED.iter().any(|allowed| relative.starts_with(allowed)) {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read source");
        if names_inbox(&text) {
            offenders.push(relative);
        }
    }
    offenders.sort();
    assert!(
        offenders.is_empty(),
        "depend on otto_core::mailbox::Mailbox instead of Inbox in {offenders:?}"
    );
}
