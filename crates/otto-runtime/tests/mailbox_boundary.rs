//! Source guard: consumers depend on the `Mailbox` port.
//!
//! Only the places that create the in-memory adapter name `Inbox` outside
//! tests: the runtime composition layer, the task registry that owns the
//! parent and child queues, and the runner's fallback for a task it cannot
//! find. Fix a failure by depending on `otto_core::mailbox::Mailbox`.

use std::path::{Path, PathBuf};

/// Paths under `src` that may name `Inbox`.
const ALLOWED: &[&str] = &[
    "runtime/",
    "subagent/tasks.rs",
    "subagent/tasks/recovery.rs",
    "subagent/runner.rs",
    "subagent/runner/child_run.rs",
];

fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("readable directory") {
        let path = entry.expect("readable entry").path();
        let name = path.file_name().unwrap().to_string_lossy();
        // Out-of-line test modules: `tests`, `tests.rs`, `*_tests`, `*_tests.rs`.
        let stem = name.trim_end_matches(".rs");
        if stem == "tests" || stem.ends_with("_tests") {
            continue;
        }
        if path.is_dir() {
            found.extend(sources(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
    found
}

/// Net `{` minus `}` on one line, ignoring braces inside string and char
/// literals (format strings hold `{{` and `}}`).
fn brace_balance(line: &str) -> i32 {
    let mut balance = 0;
    let mut in_string = false;
    let mut chars = line.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\\' if in_string => {
                chars.next();
            }
            '"' => in_string = !in_string,
            '\'' if !in_string => {
                // A char literal such as '{' or '\''; a lifetime has no closing quote.
                let mut ahead = chars.clone();
                let first = ahead.next();
                let close = if first == Some('\\') {
                    ahead.next();
                    ahead.next()
                } else {
                    ahead.next()
                };
                if close == Some('\'') {
                    chars = ahead;
                }
            }
            '{' if !in_string => balance += 1,
            '}' if !in_string => balance -= 1,
            _ => {}
        }
    }
    balance
}

/// Remove `#[cfg(test)]` items: the attribute line and the item through its
/// `;` or the brace closing its body. Production code after a test-only item
/// is kept.
fn non_test(source: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let mut kept = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if lines[index].trim() != "#[cfg(test)]" {
            kept.push(lines[index]);
            index += 1;
            continue;
        }
        index += 1;
        let mut depth = 0i32;
        let mut opened = false;
        while index < lines.len() {
            let line = lines[index];
            index += 1;
            depth += brace_balance(line);
            opened |= line.contains('{');
            if (opened && depth <= 0) || (!opened && line.trim_end().ends_with(';')) {
                break;
            }
        }
    }
    kept.join("\n")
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

#[test]
fn only_test_items_are_excluded_from_the_scan() {
    // Production code after a test-only module declaration is scanned.
    assert!(names_inbox(
        "#[cfg(test)]\nmod tests;\nfn run(queue: &Inbox) {}"
    ));
    // A test module and a line comment are not.
    let test_module = "#[cfg(test)]\nmod tests {\n    const S: &str = \"}\";\n    fn f(_: &Inbox) {}\n}\n// Inbox";
    assert!(!names_inbox(test_module));
}
