//! Source scanning shared by the boundary tests: the production source files
//! of a directory and a source text without its test-only items.

use std::path::{Path, PathBuf};

/// The `.rs` files of `path` (or `path` itself when it is a file), sorted,
/// without out-of-line test modules: `tests`, `tests.rs`, `*_tests` and
/// `*_tests.rs`.
pub fn sources(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(path).expect("a readable source directory") {
        let path = entry.expect("a readable entry").path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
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
    found.sort();
    found
}

/// What one line of code contributes to the brace count of an item.
#[derive(Default)]
struct LineScan {
    /// Net `{` minus `}`.
    balance: i32,
    /// Whether the line has a `{`.
    opens: bool,
    /// Whether the last code character of the line is `;`.
    ends_with_semicolon: bool,
}

/// A lexer over Rust source, line by line, that counts only braces outside
/// string literals (including raw strings), char literals and comments. Its
/// state carries across lines, so multi-line strings and block comments work.
#[derive(Default)]
struct Lexer {
    in_string: bool,
    /// The number of `#` of the raw string being read.
    raw_hashes: Option<usize>,
    /// The nesting depth of block comments.
    block_comment: u32,
}

impl Lexer {
    fn scan(&mut self, line: &str) -> LineScan {
        let chars: Vec<char> = line.chars().collect();
        let mut scan = LineScan::default();
        let mut index = 0;
        while index < chars.len() {
            let character = chars[index];
            let next = chars.get(index + 1).copied();
            if self.block_comment > 0 {
                if character == '*' && next == Some('/') {
                    self.block_comment -= 1;
                    index += 1;
                } else if character == '/' && next == Some('*') {
                    self.block_comment += 1;
                    index += 1;
                }
                index += 1;
                continue;
            }
            if let Some(hashes) = self.raw_hashes {
                if character == '"'
                    && chars[index + 1..].iter().take_while(|c| **c == '#').count() >= hashes
                {
                    self.raw_hashes = None;
                    index += hashes;
                }
                index += 1;
                continue;
            }
            if self.in_string {
                match character {
                    '\\' => index += 1,
                    '"' => self.in_string = false,
                    _ => {}
                }
                index += 1;
                continue;
            }
            match character {
                '/' if next == Some('/') => break,
                '/' if next == Some('*') => {
                    self.block_comment = 1;
                    index += 1;
                }
                '"' => self.in_string = true,
                'r' if raw_string_start(&chars[index + 1..]).is_some() => {
                    let hashes = raw_string_start(&chars[index + 1..]).unwrap();
                    self.raw_hashes = Some(hashes);
                    index += hashes + 1;
                }
                '\'' => {
                    // A char literal such as '{' or '\''; a lifetime has no closing quote.
                    let close = if next == Some('\\') {
                        index + 3
                    } else {
                        index + 2
                    };
                    if chars.get(close) == Some(&'\'') {
                        index = close;
                    }
                }
                '{' => {
                    scan.balance += 1;
                    scan.opens = true;
                }
                '}' => scan.balance -= 1,
                _ => {}
            }
            if !character.is_whitespace() && !self.in_string && self.raw_hashes.is_none() {
                scan.ends_with_semicolon = character == ';';
            }
            index += 1;
        }
        scan
    }
}

/// The number of `#` when `rest` (the text after an `r`) opens a raw string.
fn raw_string_start(rest: &[char]) -> Option<usize> {
    let hashes = rest.iter().take_while(|c| **c == '#').count();
    (rest.get(hashes) == Some(&'"')).then_some(hashes)
}

/// Whether `line` is an attribute that makes the next item test-only.
fn is_test_only_attribute(line: &str) -> bool {
    let line = line.trim();
    line == "#[cfg(test)]" || line == "#[cfg(any(test, feature = \"test-support\"))]"
}

/// The source without its test-only items. Each item after a `#[cfg(test)]`
/// or `#[cfg(any(test, feature = "test-support"))]` line, whether a test
/// module of any name or a test helper, is removed through its `;` or the
/// brace closing its body. Removed lines become empty, so line numbers stay
/// valid, and production code after a test-only item is kept.
pub fn non_test(source: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let mut kept = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if !is_test_only_attribute(lines[index]) {
            kept.push(lines[index]);
            index += 1;
            continue;
        }
        kept.push("");
        index += 1;
        let mut lexer = Lexer::default();
        let mut depth = 0i32;
        let mut opened = false;
        while index < lines.len() {
            let scan = lexer.scan(lines[index]);
            index += 1;
            kept.push("");
            depth += scan.balance;
            opened |= scan.opens;
            if (opened && depth <= 0) || (!opened && scan.ends_with_semicolon) {
                break;
            }
        }
    }
    kept.join("\n")
}
