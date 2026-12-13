//! Numbered rows of the unified diff that `edit` and `write` return.
//!
//! The diff format is the one of `otto-application`'s `edit/diff.rs` and
//! `write.rs::replacement_diff`: `@@ -a,b +c,d @@` headers, then rows that
//! start with a space (context), `-` (removed) or `+` (added). The text
//! after the diff, such as a note or the truncation line, is kept as note
//! rows.

/// What a row of the shown diff is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowKind {
    Context,
    Added,
    Removed,
    /// The `...` between two hunks.
    Separator,
    /// A line that is not a diff row: a note, a truncation line, or the
    /// `\ No newline at end of file` marker.
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub kind: RowKind,
    /// Line number in the new file (context, added) or the old file
    /// (removed); `None` for separators and notes.
    pub number: Option<usize>,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Diff {
    pub rows: Vec<Row>,
    pub added: usize,
    pub removed: usize,
}

/// Where the parser is in the output.
enum Position {
    /// Before the first hunk header.
    Start,
    /// Inside a hunk; the next context or added row has this new-file
    /// number and the next context or removed row this old-file number.
    Hunk { old: usize, new: usize },
    /// After the last diff row: everything left is a note.
    Notes,
}

/// Parses `output` (the text after the `edited <path>` / `wrote <path>`
/// line). `None` when it holds no hunk.
pub(super) fn parse(output: &str) -> Option<Diff> {
    let mut diff = Diff {
        rows: Vec::new(),
        added: 0,
        removed: 0,
    };
    let mut position = Position::Start;
    let mut hunks = 0usize;
    for line in output.lines() {
        if let Some(header) = line.strip_prefix("@@ ") {
            let (old, new) = hunk_starts(header);
            if hunks > 0 {
                diff.rows.push(row(RowKind::Separator, None, "..."));
            }
            hunks += 1;
            position = Position::Hunk { old, new };
            continue;
        }
        match &mut position {
            Position::Start => {}
            Position::Hunk { old, new } => {
                let text = line.get(1..).unwrap_or_default();
                match line.as_bytes().first() {
                    Some(b' ') => {
                        diff.rows.push(row(RowKind::Context, Some(*new), text));
                        *old += 1;
                        *new += 1;
                    }
                    Some(b'+') => {
                        diff.rows.push(row(RowKind::Added, Some(*new), text));
                        diff.added += 1;
                        *new += 1;
                    }
                    Some(b'-') => {
                        diff.rows.push(row(RowKind::Removed, Some(*old), text));
                        diff.removed += 1;
                        *old += 1;
                    }
                    Some(b'\\') => diff.rows.push(row(RowKind::Note, None, line)),
                    _ => {
                        position = Position::Notes;
                        push_note(&mut diff, line);
                    }
                }
            }
            Position::Notes => push_note(&mut diff, line),
        }
    }
    (hunks > 0).then_some(diff)
}

fn row(kind: RowKind, number: Option<usize>, text: &str) -> Row {
    Row {
        kind,
        number,
        text: text.to_owned(),
    }
}

fn push_note(diff: &mut Diff, line: &str) {
    if !line.trim().is_empty() {
        diff.rows.push(row(RowKind::Note, None, line));
    }
}

/// The old-file and new-file start lines of `-a,b +c,d @@`. A header that
/// does not parse starts both at 1.
fn hunk_starts(header: &str) -> (usize, usize) {
    let start = |prefix: char, part: Option<&str>| {
        part.and_then(|part| part.strip_prefix(prefix))
            .and_then(|range| range.split(',').next())
            .and_then(|number| number.parse().ok())
            .unwrap_or(1)
    };
    let mut parts = header.split_whitespace();
    let old = start('-', parts.next());
    let new = start('+', parts.next());
    (old, new)
}

/// The rows as `(kind, text)` for display: numbered rows are
/// `<number> <marker> <text>` with the number right-aligned to the widest
/// number among `rows`; separators and notes are shown as they are.
pub(super) fn format_rows(rows: &[Row]) -> Vec<(RowKind, String)> {
    let width = rows
        .iter()
        .filter_map(|row| row.number)
        .map(|number| number.to_string().len())
        .max()
        .unwrap_or(0);
    rows.iter()
        .map(|row| {
            let text = match (row.number, row.kind) {
                (Some(number), kind) => {
                    let marker = match kind {
                        RowKind::Added => '+',
                        RowKind::Removed => '-',
                        _ => ' ',
                    };
                    format!("{number:>width$} {marker} {}", row.text)
                }
                (None, _) => row.text.clone(),
            };
            (row.kind, text)
        })
        .collect()
}

/// `Added 2 lines, removed 1 line`; a part that is zero is left out.
pub(super) fn summary(added: usize, removed: usize) -> String {
    let count = |number: usize| format!("{number} {}", if number == 1 { "line" } else { "lines" });
    match (added, removed) {
        (0, 0) => "(no textual changes)".to_owned(),
        (added, 0) => format!("Added {}", count(added)),
        (0, removed) => format!("Removed {}", count(removed)),
        (added, removed) => format!("Added {}, removed {}", count(added), count(removed)),
    }
}
