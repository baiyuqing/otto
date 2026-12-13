//! Dependency guards for the reusable TUI interaction layer.

use std::path::{Path, PathBuf};

fn rust_sources(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(path).expect("source directory is readable") {
        let path = entry.expect("source entry is readable").path();
        let name = path.file_name().unwrap().to_string_lossy();
        // Out-of-line test modules: `tests`, `tests.rs`, `*_tests`, `*_tests.rs`.
        let stem = name.trim_end_matches(".rs");
        if stem == "tests" || stem.ends_with("_tests") {
            continue;
        }
        if path.is_dir() {
            files.extend(rust_sources(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// `source` without its `#[cfg(test)]` items: each such attribute, the
/// attributes after it and the item through its `;` or closing brace.
fn production(source: &str) -> String {
    const MARKER: &str = "#[cfg(test)]";
    let masked = mask(source);
    let mut kept = String::with_capacity(source.len());
    let mut from = 0;
    while let Some(found) = masked[from..].find(MARKER) {
        let start = from + found;
        kept.push_str(&source[from..start]);
        from = item_end(masked.as_bytes(), start + MARKER.len());
    }
    kept.push_str(&source[from..]);
    kept
}

/// The offset after the item that starts at `start` in masked source: after
/// its first `;` outside brackets, or after the brace that closes its body.
fn item_end(masked: &[u8], start: usize) -> usize {
    let mut depth = 0usize;
    for (offset, &byte) in masked[start..].iter().enumerate() {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return start + offset + 1;
                }
            }
            b';' if depth == 0 => return start + offset + 1,
            _ => {}
        }
    }
    masked.len()
}

/// Whether `line` starts a `use` declaration, with or without a visibility.
fn starts_use(line: &str) -> bool {
    let rest = match line.strip_prefix("pub") {
        Some(rest) if rest.starts_with('(') => rest.find(')').map_or("", |end| &rest[end + 1..]),
        Some(rest) => rest,
        None => line,
    };
    rest.trim_start().starts_with("use ")
}

fn imports(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current = String::new();
    for line in production(source).lines() {
        let line = line.trim();
        if current.is_empty() && starts_use(line) {
            current.push_str(line);
        } else if !current.is_empty() {
            current.push(' ');
            current.push_str(line);
        } else {
            continue;
        }
        if current.contains(';') {
            found.push(std::mem::take(&mut current));
        }
    }
    found
}

/// Production code with comments and literals blanked.
fn code(source: &str) -> String {
    mask(&production(source))
}

/// `source` with comments and string and character literals replaced by
/// spaces; byte offsets and line breaks are unchanged.
fn mask(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut output = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/*") {
            i += 2;
            let mut depth = 1;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if let Some(end) = raw_string_end(bytes, i) {
            i = end;
        } else if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
        } else if let Some(end) = char_literal_end(source, i) {
            i = end;
        } else {
            i += 1;
            continue;
        }
        for byte in &mut output[start..i] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(output).expect("blanking whole characters preserves UTF-8")
}

/// The offset after a character literal at `start`, or `None` when the `'`
/// there begins a lifetime or a label.
fn char_literal_end(source: &str, start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    if bytes[start] != b'\'' {
        return None;
    }
    if bytes.get(start + 1) == Some(&b'\\') {
        // The escaped character is at `start + 2`; `'\''` closes at `start + 3`.
        let from = (start + 3).min(bytes.len());
        let close = bytes[from..].iter().position(|&byte| byte == b'\'')?;
        return Some(from + close + 1);
    }
    let width = source.get(start + 1..)?.chars().next()?.len_utf8();
    (bytes.get(start + 1 + width) == Some(&b'\'')).then_some(start + 2 + width)
}

fn raw_string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let raw_start = if bytes[start..].starts_with(b"br") || bytes[start..].starts_with(b"cr") {
        start + 1
    } else {
        start
    };
    if bytes.get(raw_start) != Some(&b'r') {
        return None;
    }
    let mut quote = raw_start + 1;
    while bytes.get(quote) == Some(&b'#') {
        quote += 1;
    }
    if bytes.get(quote) != Some(&b'"') {
        return None;
    }
    let hashes = quote - raw_start - 1;
    let mut i = quote + 1;
    while i < bytes.len() {
        if bytes[i] == b'"'
            && bytes.get(i + 1..i + 1 + hashes) == Some(&bytes[quote + 1..quote + 1 + hashes])
        {
            return Some(i + 1 + hashes);
        }
        i += 1;
    }
    Some(bytes.len())
}

fn has_identifier(source: &str, needle: &str) -> bool {
    let source = code(source);
    source.match_indices(needle).any(|(start, _)| {
        let end = start + needle.len();
        let is_word =
            |byte: Option<u8>| byte.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
        !is_word(source.as_bytes().get(start.wrapping_sub(1)).copied())
            && !is_word(source.as_bytes().get(end).copied())
    })
}

fn forbidden(source: &str, rules: &[(&str, &str)]) -> Vec<String> {
    rules
        .iter()
        .filter_map(|(marker, reason)| source.contains(marker).then_some((*reason).to_string()))
        .collect()
}

fn kernel_offenses(source: &str) -> Vec<String> {
    let mut offenses = Vec::new();
    for import in imports(source) {
        offenses.extend(forbidden(
            &import,
            &[
                ("ratatui", "terminal rendering"),
                ("crossterm", "terminal events"),
                ("::backend", "TUI backend"),
                ("otto_application::app", "application service"),
                ("Controller", "controller handle"),
                ("Remote", "remote handle"),
            ],
        ));
    }
    offenses
}

fn feature_offenses(source: &str) -> Vec<String> {
    let source = production(source);
    let mut offenses = Vec::new();
    for import in imports(&source) {
        offenses.extend(forbidden(
            &import,
            &[
                ("ratatui", "terminal rendering"),
                ("crossterm", "terminal events"),
            ],
        ));
    }
    for identifier in ["KeyCode", "KeyEvent", "Controller", "Remote"] {
        if has_identifier(&source, identifier) {
            offenses.push(format!("terminal or service handle `{identifier}`"));
        }
    }
    offenses
}

fn rendering_offenses(source: &str) -> Vec<String> {
    let source = production(source);
    let mut offenses = Vec::new();
    for import in imports(&source) {
        offenses.extend(forbidden(
            &import,
            &[
                ("Controller", "controller handle"),
                ("Remote", "remote handle"),
                ("::backend", "backend handle"),
                ("std::fs", "filesystem access"),
                ("std::net", "network access"),
                ("tokio::fs", "filesystem access"),
                ("tokio::net", "network access"),
                ("reqwest", "network client"),
            ],
        ));
    }
    for identifier in ["Controller", "Remote", "TcpStream", "File", "OpenOptions"] {
        if has_identifier(&source, identifier) {
            offenses.push(format!("service or I/O handle `{identifier}`"));
        }
    }
    offenses
}

#[test]
fn boundary_helpers_reject_forbidden_code_and_ignore_tests_and_comments() {
    assert!(kernel_offenses("use crossterm::event::KeyCode;").contains(&"terminal events".into()));
    assert!(
        kernel_offenses("use otto_application::app::Info;").contains(&"application service".into())
    );
    assert!(
        feature_offenses("use otto_application::app::Controller; fn f() { let _: KeyCode; }").len()
            >= 2
    );
    assert!(rendering_offenses("use std::fs::File; fn f() { File::open(\"x\"); }").len() >= 2);
    assert!(
        kernel_offenses("// use ratatui::Frame;\n#[cfg(test)]\nuse crossterm::event::KeyCode;")
            .is_empty()
    );
    assert!(feature_offenses("// Controller KeyEvent\nlet title = \"Remote\";").is_empty());
    assert!(
        feature_offenses("use otto_application::app::Info; use super::backend::{Request, Reply};")
            .is_empty()
    );
    assert!(
        rendering_offenses("use crate::terminal::tui::app::{App, TurnStatus}; use ratatui::Frame;")
            .is_empty()
    );
    // A test-only item ends at its `;` or at the brace closing its body; the
    // code after it is production code.
    assert!(
        kernel_offenses("#[cfg(test)]\nmod tests;\nuse ratatui::Frame;")
            .contains(&"terminal rendering".into())
    );
    assert!(
        kernel_offenses(
            "#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    fn f(_: [u8; 4]) -> &'static str { \"}\" }\n}\nuse crossterm::event::KeyCode;"
        )
        .contains(&"terminal events".into())
    );
    // A lifetime does not start a character literal.
    assert!(
        feature_offenses("fn f<'a>(_: KeyCode, s: &'a str) -> char { '\\'' }")
            .contains(&"terminal or service handle `KeyCode`".into())
    );
    // A `use` with a visibility is an import.
    assert!(
        kernel_offenses("pub(super) use ratatui::Frame;").contains(&"terminal rendering".into())
    );
    assert!(
        kernel_offenses("pub use crossterm::event::KeyCode;").contains(&"terminal events".into())
    );
}

#[test]
fn interaction_kernel_has_no_terminal_backend_or_service_imports() {
    let tui = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/terminal/tui");
    let mut files = vec![tui.join("interaction.rs")];
    files.extend(rust_sources(&tui.join("interaction")));
    let offenses = scan(&files, kernel_offenses);
    assert!(
        offenses.is_empty(),
        "interaction kernel boundary violations:\n{}",
        offenses.join("\n")
    );
}

#[test]
fn feature_presenters_do_not_own_terminal_or_service_handles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/terminal/tui/features");
    let files = rust_sources(&root);
    let offenses = scan(&files, feature_offenses);
    assert!(
        offenses.is_empty(),
        "feature boundary violations:\n{}",
        offenses.join("\n")
    );
}

#[test]
fn rendering_reads_views_and_snapshots_without_io_or_services() {
    let tui = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/terminal/tui");
    let mut files = vec![tui.join("widgets.rs"), tui.join("render.rs")];
    files.extend(rust_sources(&tui.join("render")));
    let offenses = scan(&files, rendering_offenses);
    assert!(
        offenses.is_empty(),
        "rendering boundary violations:\n{}",
        offenses.join("\n")
    );
}

fn scan(files: &[PathBuf], check: fn(&str) -> Vec<String>) -> Vec<String> {
    let mut offenses = Vec::new();
    for path in files {
        let source = std::fs::read_to_string(path).expect("a readable source file");
        for offense in check(&source) {
            offenses.push(format!("{}: {offense}", path.display()));
        }
    }
    offenses.sort();
    offenses
}
