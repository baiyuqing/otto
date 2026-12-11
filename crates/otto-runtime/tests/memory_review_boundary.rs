//! Source guard: no model-facing tool may decide a memory candidate.
//!
//! Tools (`src/tool/`) run on the model's behalf, so they may only queue
//! candidates (`Service::propose`). Review is a human act, reached through the
//! REPL/TUI commands and the ACP `_otto/memory/*` requests, which the model
//! cannot send. Fix a
//! failure by moving the review call to a human-driven entry point.

use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[".review(", "ReviewRequest", "ReviewDecision"];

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

/// The forbidden tokens in the production code of `source`.
fn violations(source: &str) -> Vec<&'static str> {
    let production = non_test(source);
    FORBIDDEN
        .iter()
        .copied()
        .filter(|token| production.contains(token))
        .collect()
}

#[test]
fn model_facing_tools_never_decide_a_memory_candidate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tool");
    let mut found = Vec::new();
    for path in sources(&root) {
        let text = std::fs::read_to_string(&path).expect("readable source");
        for token in violations(&text) {
            found.push(format!("{}: contains {token}", path.display()));
        }
    }
    assert!(
        found.is_empty(),
        "a tool decides memory candidates; only a human may review: {found:#?}"
    );
}

#[test]
fn only_test_items_are_excluded_from_the_scan() {
    // Production code after a test-only module declaration is scanned.
    assert_eq!(
        violations("#[cfg(test)]\nmod tests;\nfn run() { service.review(id); }"),
        [".review("]
    );
    // A test module, including a `}` inside one of its strings, is not.
    let test_module = "#[cfg(test)]\nmod tests {\n    const S: &str = \"}\";\n    fn f() { service.review(id); }\n}";
    assert!(violations(test_module).is_empty());
}
