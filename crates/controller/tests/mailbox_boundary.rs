//! Source guard: consumers depend on the `Mailbox` port.
//!
//! Only the places that create the in-memory adapter name `Inbox` outside
//! tests: the composition code of `otto-assembly`. Fix a failure by depending
//! on `otto_core::mailbox::Mailbox`.

mod source_scan;

use std::path::Path;

use source_scan::{non_test, sources};

/// Source roots to scan, as a label and a directory relative to this crate. The label
/// starts the relative paths below.
const ROOTS: &[(&str, &str)] = &[("assembly", "../assembly/src"), ("controller", "src")];

/// Paths that may name `Inbox`: the composition code of `otto-assembly`, that is
/// everything in it except the test-only modules `faults` and `fixtures`.
fn allowed(relative: &str) -> bool {
    relative.starts_with("assembly/")
        && !relative.starts_with("assembly/faults/")
        && !relative.starts_with("assembly/fixtures")
}

/// Whether a production line of `source`, outside line comments, names `Inbox`.
fn names_inbox(source: &str) -> bool {
    non_test(source)
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .any(|line| line.contains("Inbox"))
}

#[test]
fn only_composition_code_names_the_concrete_inbox() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut offenders = Vec::new();
    for (label, directory) in ROOTS {
        let root = manifest.join(directory);
        for path in sources(&root) {
            let relative = format!(
                "{label}/{}",
                path.strip_prefix(&root)
                    .expect("under src")
                    .to_string_lossy()
                    .replace('\\', "/")
            );
            if allowed(&relative) {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read source");
            if names_inbox(&text) {
                offenders.push(relative);
            }
        }
    }
    offenders.sort();
    assert!(
        offenders.is_empty(),
        "depend on otto_core::mailbox::Mailbox instead of Inbox in {offenders:?}"
    );
}
