//! The default (compact) view of a tool call: a header with the main
//! argument, then a bounded part of the result.
//!
//! Running headers use the local execution clock. Tool output is
//! untrusted, so every displayed line is control-escaped and cut to one
//! terminal row; the row count of a call is therefore bounded by the caps
//! below, whatever the output holds.

use otto_core::model::{EffectCertainty, OperationDisposition};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::diff_rows::{self, RowKind};
use super::{Entry, gutter, tool_failed, tool_outcome_label, tool_styles};
use crate::tui::layout::escape_single_line_text;

/// Terminal rows the header may take.
const HEADER_ROWS: usize = 2;
/// Output lines shown for `bash`, failures and tools without a dedicated view.
const OUTPUT_LINE_CAP: usize = 4;
/// Diff and note rows shown for `edit` and `write`.
const DIFF_ROW_CAP: usize = 12;
const NO_OUTPUT: &str = "(No output)";
const TAB_COLUMNS: &str = "    ";

/// How far a tool call got. Decides which rows the result shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Running,
    Cancelled,
    /// The runtime cannot tell whether the call changed anything.
    EffectUnknown,
    Failed,
    /// Finished without failing but did not complete (did not run, or ran
    /// with no effect); the outcome label says which.
    NotCompleted,
    Succeeded,
}

impl Outcome {
    fn of(entry: &Entry) -> Self {
        if !entry.tool_done {
            Self::Running
        } else if entry.disposition == Some(OperationDisposition::Cancelled) {
            Self::Cancelled
        } else if entry.effect_certainty == Some(EffectCertainty::Unknown) {
            Self::EffectUnknown
        } else if tool_failed(entry) {
            Self::Failed
        } else if matches!(
            entry.effect_certainty,
            Some(EffectCertainty::NotStarted | EffectCertainty::KnownNoEffect)
        ) {
            Self::NotCompleted
        } else {
            Self::Succeeded
        }
    }

    fn status(self) -> Option<&'static str> {
        match self {
            Self::Running => Some("running"),
            Self::Cancelled => Some("cancelled"),
            Self::EffectUnknown => Some("effect unknown"),
            Self::Failed => Some("error"),
            Self::NotCompleted | Self::Succeeded => None,
        }
    }
}

/// One result row before it is cut to the terminal width.
struct Row {
    text: String,
    style: Style,
    hint: bool,
}

/// The header and the result rows of a tool call in the default view.
pub(super) fn compact_lines(entry: &Entry, width: usize) -> Vec<Line<'static>> {
    let (marker_style, result_style) = tool_styles(entry);
    let mut lines = header_lines(entry, marker_style, width);
    lines.extend(result_lines(
        result_rows(entry, Outcome::of(entry), result_style),
        result_style,
        width,
    ));
    lines
}

/// Offsets of actual overflow hints; output text with the same glyphs is not a hint.
pub(super) fn hint_rows(entry: &Entry, width: usize) -> Vec<(usize, usize, usize)> {
    let (marker, base) = tool_styles(entry);
    let header = header_lines(entry, marker, width).len();
    let columns = width.saturating_sub(gutter::RESULT_MARK.width()).max(1);
    result_rows(entry, Outcome::of(entry), base)
        .into_iter()
        .enumerate()
        .filter(|(_, row)| row.hint)
        .filter_map(|(index, row)| {
            let displayed = fit(&escape_single_line_text(&row.text), columns);
            let hint = "(Ctrl+O)";
            displayed.ends_with(hint).then(|| {
                let start = gutter::RESULT_MARK.width() + displayed.width() - hint.width();
                (header + index, start, start + hint.width())
            })
        })
        .collect()
}

/// `⏺ name(argument)`, at most [`HEADER_ROWS`] rows. A longer argument is
/// cut and ends with `…`.
fn header_lines(entry: &Entry, marker_style: Style, width: usize) -> Vec<Line<'static>> {
    let elapsed = entry.execution_elapsed(std::time::Instant::now());
    let build = |argument: Option<&str>| {
        let mut spans = vec![Span::styled(
            entry.tool_name.clone(),
            Style::default().add_modifier(Modifier::BOLD),
        )];
        if let Some(argument) = argument {
            spans.push(Span::raw(format!("({argument})")));
        }
        if let Some(duration) = elapsed {
            spans.push(Span::styled(
                format!(" · {:.1}s", duration.as_secs_f64()),
                Style::default().add_modifier(Modifier::DIM),
            ));
        }
        gutter::block(
            &[Line::from(spans)],
            gutter::BULLET_MARK,
            marker_style,
            width,
        )
    };
    let Some(argument) = main_argument(entry) else {
        return build(None);
    };
    let characters: Vec<char> = argument.chars().collect();
    let prefix = |count: usize| characters[..count].iter().collect::<String>();
    let full = build(Some(&argument));
    if full.len() <= HEADER_ROWS {
        return full;
    }
    // The largest prefix whose `prefix…` still fits; row count never
    // decreases as the prefix grows.
    let (mut fits, mut too_long) = (0usize, characters.len());
    while fits + 1 < too_long {
        let middle = (fits + too_long) / 2;
        if build(Some(&format!("{}…", prefix(middle)))).len() <= HEADER_ROWS {
            fits = middle;
        } else {
            too_long = middle;
        }
    }
    let mut cut = build(Some(&format!("{}…", prefix(fits))));
    // A width so small that even `name(…)` needs more rows.
    cut.truncate(HEADER_ROWS);
    cut
}

#[derive(serde::Deserialize)]
pub(super) struct ProcessInvocation {
    pub(super) program: String,
    pub(super) args: Vec<String>,
}

impl ProcessInvocation {
    fn preview(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(|word| {
                if !word.is_empty()
                    && word
                        .chars()
                        .all(|ch| ch.is_alphanumeric() || "_./-+=:@%".contains(ch))
                {
                    word.to_owned()
                } else {
                    process_word(word)
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Quote a literal program or argument for display, not for shell execution.
pub(super) fn process_word(word: &str) -> String {
    escape_single_line_text(&serde_json::Value::String(word.to_owned()).to_string())
}

/// The preview after the tool name, built from known presentation fields.
fn main_argument(entry: &Entry) -> Option<String> {
    if entry.tool_name == "run_process" {
        return serde_json::from_str::<ProcessInvocation>(&entry.tool_args)
            .ok()
            .map(|call| call.preview());
    }
    let args = serde_json::from_str::<serde_json::Value>(&entry.tool_args).unwrap_or_default();
    let field = |key: &str| {
        args.get(key)
            .and_then(|value| value.as_str())
            .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
            .map(|line| escape_single_line_text(line.trim()))
    };
    match entry.tool_name.as_str() {
        "read" | "write" | "edit" | "ls" => field("path"),
        "grep" | "find" => match (field("pattern"), field("path")) {
            (Some(pattern), Some(path)) => Some(format!("\"{pattern}\" in {path}")),
            (Some(pattern), None) => Some(format!("\"{pattern}\"")),
            (None, path) => path,
        },
        "web_fetch" => field("url"),
        "web_search" => field("query"),
        "skill" => field("name"),
        "bash" => field("command"),
        _ => None,
    }
}

fn result_rows(entry: &Entry, outcome: Outcome, base: Style) -> Vec<Row> {
    let row = |text: String| Row {
        text,
        style: base,
        hint: false,
    };
    match outcome {
        Outcome::Running => vec![row("running".into())],
        Outcome::Succeeded => succeeded_rows(entry, base),
        Outcome::Cancelled | Outcome::EffectUnknown | Outcome::Failed | Outcome::NotCompleted => {
            let output = ToolOutput::of(entry);
            let mut head: Vec<String> = outcome.status().map(str::to_owned).into_iter().collect();
            head.extend(tool_outcome_label(entry).map(str::to_owned));
            head.extend(output.exit.clone());
            let mut rows = vec![row(head.join(" · "))];
            rows.extend(capped(output.error_lines(), OUTPUT_LINE_CAP, base));
            rows
        }
    }
}

fn succeeded_rows(entry: &Entry, base: Style) -> Vec<Row> {
    let output = entry.tool_output.as_str();
    let summary = |text: String| {
        vec![Row {
            text,
            style: base,
            hint: false,
        }]
    };
    match entry.tool_name.as_str() {
        "edit" | "write" => edit_rows(output, base),
        "bash" | "run_process" => {
            let output = ToolOutput::of(entry);
            let mut rows = capped(output.success_lines(), OUTPUT_LINE_CAP, base);
            let status = output.exit.unwrap_or_else(|| "completed".into());
            rows.insert(
                0,
                Row {
                    text: status,
                    style: base,
                    hint: false,
                },
            );
            rows
        }
        "read" => summary(read_summary(output)),
        "update_plan" => summary(first_line(output).unwrap_or(NO_OUTPUT).to_owned()),
        "skill" => {
            let name = main_argument(entry);
            summary(match (name, first_line(output)) {
                (Some(name), _) => format!("{name} · completed"),
                (None, line) => line.unwrap_or(NO_OUTPUT).to_owned(),
            })
        }
        "list_models" if !output.trim().is_empty() => {
            let shown = output
                .lines()
                .filter(|line| !line.trim().is_empty() && !line.starts_with('['))
                .count();
            summary(format!("{shown} models shown"))
        }
        _ => capped(output_lines(output), OUTPUT_LINE_CAP, base),
    }
}

/// `edit` and `write` results: `edited <path>` / `wrote <path>`, then the
/// diff. The first line repeats the path the header already shows.
fn edit_rows(output: &str, base: Style) -> Vec<Row> {
    let body = match output.split_once('\n') {
        Some((first, rest)) if first.starts_with("edited ") || first.starts_with("wrote ") => rest,
        _ => output,
    };
    let Some(diff) = diff_rows::parse(body) else {
        return capped(output_lines(body), OUTPUT_LINE_CAP, base);
    };
    let shown = diff.rows.len().min(DIFF_ROW_CAP);
    let mut rows = vec![Row {
        text: diff_rows::summary(diff.added, diff.removed),
        style: base,
        hint: false,
    }];
    for (kind, text) in diff_rows::format_rows(&diff.rows[..shown]) {
        let style = match kind {
            RowKind::Added => Style::default().fg(Color::Green),
            RowKind::Removed => Style::default().fg(Color::Red),
            RowKind::Context | RowKind::Separator | RowKind::Note => base,
        };
        rows.push(Row {
            text,
            style,
            hint: false,
        });
    }
    if diff.rows.len() > shown {
        rows.push(overflow(diff.rows.len() - shown, base));
    }
    rows
}

/// `Read N lines`, counting the file lines and not the truncation notice
/// `read` appends.
fn read_summary(output: &str) -> String {
    if output.starts_with("Read Bash log excerpt") {
        return first_line(output).unwrap_or_default().to_owned();
    }
    let content = output.split("\n[truncated:").next().unwrap_or_default();
    let count = content.lines().count();
    format!("Read {count} {}", if count == 1 { "line" } else { "lines" })
}

/// The first `cap` lines, then a row that counts the rest. No lines at all
/// is `(No output)`.
fn capped(lines: Vec<String>, cap: usize, style: Style) -> Vec<Row> {
    if lines.is_empty() {
        return vec![Row {
            text: NO_OUTPUT.into(),
            style,
            hint: false,
        }];
    }
    let rest = lines.len().saturating_sub(cap);
    let mut rows: Vec<Row> = lines
        .into_iter()
        .take(cap)
        .map(|text| Row {
            text,
            style,
            hint: false,
        })
        .collect();
    if rest > 0 {
        rows.push(overflow(rest, style));
    }
    rows
}

fn overflow(count: usize, style: Style) -> Row {
    Row {
        text: format!(
            "… +{count} {} (Ctrl+O)",
            if count == 1 { "line" } else { "lines" }
        ),
        style,
        hint: true,
    }
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().find(|line| !line.trim().is_empty())
}

fn output_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// Lines of a tool result, split the way `bash` formats them.
///
/// `bash` returns `stdout:` and `stderr:` sections and metadata lines
/// (`exit_code:`, and in older transcripts `stdout_bytes:` and log paths,
/// ...); only the sections and
/// the exit line are of use here. Output without sections (an error message,
/// or another tool's text) is kept as `plain` lines.
struct ToolOutput {
    stdout: Vec<String>,
    stderr: Vec<String>,
    plain: Vec<String>,
    sections: bool,
    exit: Option<String>,
    /// Byte counts from the `stdout_bytes:` / `stderr_bytes:` lines. An
    /// older transcript's stored bash result holds these and no output text.
    stdout_bytes: usize,
    stderr_bytes: usize,
}

/// Where the bash parser is in the output.
#[derive(Clone, Copy)]
enum Section {
    Before,
    Stdout,
    Stderr,
    After,
}

const METADATA_PREFIXES: [&str; 8] = [
    "stdout_bytes:",
    "stderr_bytes:",
    "stdout_log:",
    "stderr_log:",
    "exit_code:",
    "status:",
    "sandbox_denied:",
    "hint:",
];

impl ToolOutput {
    fn of(entry: &Entry) -> Self {
        let mut parsed = Self {
            stdout: Vec::new(),
            stderr: Vec::new(),
            plain: Vec::new(),
            sections: false,
            exit: None,
            stdout_bytes: 0,
            stderr_bytes: 0,
        };
        // Process tools share the same section and metadata format.
        if !matches!(entry.tool_name.as_str(), "bash" | "run_process") {
            parsed.plain = output_lines(&entry.tool_output);
            return parsed;
        }
        let mut section = Section::Before;
        for line in entry.tool_output.lines() {
            // `bash_output.rs` `render` writes `output_bytes:` into a section
            // when a stream exceeds its limit; `full_output:` is a log path in
            // older transcripts. A real output line with exactly these
            // prefixes is hidden too.
            if line.starts_with("output_bytes:") || line.starts_with("full_output:") {
                continue;
            }
            if let Some(count) = line.strip_prefix("stdout_bytes: ") {
                parsed.stdout_bytes = count.trim().parse().unwrap_or(0);
            } else if let Some(count) = line.strip_prefix("stderr_bytes: ") {
                parsed.stderr_bytes = count.trim().parse().unwrap_or(0);
            }
            let metadata = METADATA_PREFIXES
                .iter()
                .any(|prefix| line.starts_with(prefix));
            if matches!(section, Section::Before | Section::Stderr | Section::After)
                && (line.starts_with("exit_code: ") || line.starts_with("status: "))
            {
                parsed.exit.get_or_insert_with(|| line.to_owned());
            }
            section = match (section, line) {
                (Section::Before, "stdout:") => Section::Stdout,
                (Section::Before | Section::Stdout, "stderr:") => Section::Stderr,
                (Section::Stderr, _) if metadata => Section::After,
                (section, _) => section,
            };
            if line == "stdout:" || line == "stderr:" {
                parsed.sections = true;
                continue;
            }
            if line.trim().is_empty() {
                continue;
            }
            match section {
                Section::Stdout => parsed.stdout.push(line.to_owned()),
                Section::Stderr => parsed.stderr.push(line.to_owned()),
                Section::Before if !metadata => parsed.plain.push(line.to_owned()),
                Section::Before | Section::After => {}
            }
        }
        parsed
    }

    /// Output of a call that succeeded: stdout, then stderr.
    fn success_lines(&self) -> Vec<String> {
        if self.sections {
            [self.stdout.clone(), self.stderr.clone()].concat()
        } else {
            self.unsectioned_lines()
        }
    }

    /// Output without sections: plain text, or, for a stored result that
    /// holds only metadata, one row with the byte counts (never a log path).
    fn unsectioned_lines(&self) -> Vec<String> {
        if !self.plain.is_empty() {
            return self.plain.clone();
        }
        if self.stdout_bytes == 0 && self.stderr_bytes == 0 {
            return Vec::new();
        }
        let bytes = |count: usize| format!("{count} {}", if count == 1 { "byte" } else { "bytes" });
        vec![format!(
            "stdout {} · stderr {}",
            bytes(self.stdout_bytes),
            bytes(self.stderr_bytes)
        )]
    }

    /// Output shown under a failure: stderr first, since it holds the reason.
    fn error_lines(&self) -> Vec<String> {
        if self.sections {
            [self.stderr.clone(), self.stdout.clone()].concat()
        } else {
            self.unsectioned_lines()
        }
    }
}

/// Each row under the result mark, cut to one terminal row.
fn result_lines(rows: Vec<Row>, mark_style: Style, width: usize) -> Vec<Line<'static>> {
    let indent = gutter::continuation(gutter::RESULT_MARK);
    let columns = width.saturating_sub(gutter::RESULT_MARK.width()).max(1);
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let mark = if index == 0 {
                gutter::RESULT_MARK
            } else {
                indent.as_str()
            };
            let text = escape_single_line_text(&row.text.replace('\t', TAB_COLUMNS));
            Line::from(vec![
                Span::styled(mark.to_owned(), mark_style),
                Span::styled(fit(&text, columns), row.style),
            ])
        })
        .collect()
}

/// `text` cut to at most `columns` display columns; a cut ends with `…`.
fn fit(text: &str, columns: usize) -> String {
    if text.width() <= columns {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let cells = ch.width().unwrap_or(0);
        if used + cells + 1 > columns {
            break;
        }
        out.push(ch);
        used += cells;
    }
    out.push('…');
    out
}
