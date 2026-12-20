//! Transcript entries -> gutter-marked, pre-wrapped `ratatui` lines.
//!
//! Split out of [`super::render`] so the rules that decide what a turn looks
//! like are a pure function of (entries, details, width): no `App`, no frame,
//! no terminal. [`render_cache::RenderCache`] keeps the rows of unchanged
//! entries between frames. See [`super::gutter`] for why wrapping happens
//! here instead of in `Paragraph::wrap`.

use unicode_width::UnicodeWidthStr;

use otto_core::model::{EffectCertainty, OperationDisposition};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::entries::{Entry, EntryKind};
use super::gutter::{self, BULLET_MARK, RESULT_MARK, SYSTEM_MARK};
use super::layout::escape_plain_text;
use super::markdown;
use crate::cli::repl::USER_MARK;

mod blocks;
mod diff_rows;
pub(crate) mod render_cache;
mod tool_content;
#[cfg(test)]
mod tool_content_tests;

/// The whole transcript: every visible entry under its own gutter, with a
/// blank row between consecutive entries.
pub(crate) fn lines(entries: &[Entry], details: bool, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    for block in blocks::blocks(entries) {
        if block.separator {
            lines.push(Line::default());
        }
        lines.extend(entry_lines(&entries[block.index], details, width));
    }
    lines
}

/// Renders one entry under its gutter.
///
/// Every entry is one block under one marker: the marker starts it and an
/// aligned indent continues it, so a wrapped prompt and a multi-paragraph
/// reply each read as a single unit. A prompt is literal text the reader
/// typed and keeps its own line breaks; assistant and system text is
/// markdown; a tool call is a header plus its result.
pub(super) fn entry_lines(entry: &Entry, details: bool, width: usize) -> Vec<Line<'static>> {
    if let Some(recall) = &entry.recall {
        return super::live_recall::lines(recall, width);
    }
    if let Some(request) = &entry.approval {
        return if super::approval_display::hidden(request) {
            Vec::new()
        } else {
            super::approval_display::lines(request, width)
        };
    }
    if entry.kind == Some(EntryKind::LocalCommand) {
        let style = Style::default().add_modifier(Modifier::DIM);
        let mut text = vec![Line::from(escape_plain_text(&entry.raw))];
        if details {
            text.extend(
                escape_plain_text(&format!(
                    "Parameters: {}\n{}",
                    entry.tool_args, entry.tool_output
                ))
                .lines()
                .map(|line| Line::from(line.to_owned())),
            );
        }
        return gutter::block(&text, "›_", style, width);
    }
    if entry.kind == Some(EntryKind::Tool) {
        return tool_lines(entry, details, width);
    }
    if entry.raw.is_empty() {
        return Vec::new();
    }
    match entry.kind {
        Some(EntryKind::User) => {
            let style = Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD);
            let mut text: Vec<Line<'static>> = escape_plain_text(&entry.raw)
                .split('\n')
                .map(|line| Line::from(Span::styled(line.to_string(), style)))
                .collect();
            if !entry.input_label.is_empty() {
                text.push(Line::from(Span::styled(
                    escape_plain_text(&entry.input_label),
                    style.add_modifier(Modifier::DIM),
                )));
            }
            // Padded, so the band runs the width of the transcript rather
            // than stopping where the typed text happens to end.
            gutter::pad_rows(gutter::block(&text, USER_MARK, style, width), style, width)
        }
        Some(EntryKind::Reasoning) => {
            let dim = Style::default().add_modifier(Modifier::DIM);
            let mut text =
                markdown::render(&entry.raw, width.saturating_sub(SYSTEM_MARK.width())).lines;
            for span in text.iter_mut().flat_map(|line| line.spans.iter_mut()) {
                span.style = span.style.add_modifier(Modifier::DIM);
            }
            gutter::block(&text, SYSTEM_MARK, dim, width)
        }
        kind => {
            let (mark, style) = match kind {
                Some(EntryKind::Error) => (BULLET_MARK, Style::default().fg(Color::Red)),
                Some(EntryKind::Compaction) | Some(EntryKind::System) => {
                    (SYSTEM_MARK, Style::default().add_modifier(Modifier::DIM))
                }
                _ => (BULLET_MARK, Style::default()),
            };
            gutter::block(
                &markdown::render(&entry.raw, width.saturating_sub(mark.width())).lines,
                mark,
                style,
                width,
            )
        }
    }
}

fn tool_outcome_label(entry: &Entry) -> Option<&'static str> {
    match entry.effect_certainty? {
        EffectCertainty::Unknown => Some("Outcome unknown — check effects before retrying"),
        EffectCertainty::NotStarted => Some("Did not run"),
        EffectCertainty::KnownNoEffect => Some("Known no effect"),
        EffectCertainty::Completed => match entry.disposition? {
            OperationDisposition::Succeeded => Some("Completed"),
            OperationDisposition::Error => Some("Failed with a known result"),
            _ => None,
        },
    }
}

fn tool_failed(entry: &Entry) -> bool {
    entry.tool_error || entry.disposition == Some(OperationDisposition::Error)
}

fn is_file_diff(entry: &Entry) -> bool {
    !tool_failed(entry)
        && matches!(entry.tool_name.as_str(), "edit" | "write")
        && entry
            .tool_output
            .lines()
            .next()
            .is_some_and(|line| line.starts_with("edited ") || line.starts_with("wrote "))
        && entry
            .tool_output
            .lines()
            .skip(1)
            .any(|line| line.starts_with("@@ "))
}

fn diff_line_style(line: &str, fallback: Style) -> Style {
    if line.starts_with("@@ ") {
        Style::default().fg(Color::Cyan)
    } else if line.starts_with('+') {
        Style::default().fg(Color::Green)
    } else if line.starts_with('-') {
        Style::default().fg(Color::Red)
    } else {
        fallback
    }
}

/// The colours of a tool call's marker and of its result rows: yellow and
/// bold for an unknown effect, red for a failure, cyan marker and dim rows
/// otherwise.
fn tool_styles(entry: &Entry) -> (Style, Style) {
    if entry.effect_certainty == Some(EffectCertainty::Unknown) {
        let warning = Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD);
        (warning, warning)
    } else if tool_failed(entry) {
        let failure = Style::default().fg(Color::Red);
        (failure, failure)
    } else {
        (
            Style::default().fg(Color::Cyan),
            Style::default().add_modifier(Modifier::DIM),
        )
    }
}

/// Renders one tool call: a bulleted header, then its result indented under
/// it. The default view ([`tool_content`]) shows the main argument and a
/// bounded part of the output; `Ctrl+O` ([`super::app::App`]'s details flag)
/// shows the call id, the arguments, and the output in full.
fn tool_lines(entry: &Entry, details: bool, width: usize) -> Vec<Line<'static>> {
    if !details {
        return tool_content::compact_lines(entry, width);
    }
    let args = otto_transcript_view::format_args_compact(
        otto_events::tool_args_raw(&entry.tool_args).as_deref(),
    );
    let dim = Style::default().add_modifier(Modifier::DIM);
    let (marker_style, result_style) = tool_styles(entry);

    let mut header = vec![Span::styled(
        entry.tool_name.clone(),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    header.push(Span::styled(
        format!(" ({}, provider: {})", entry.id, entry.tool_call_id),
        dim,
    ));
    let mut lines = gutter::block(&[Line::from(header)], BULLET_MARK, marker_style, width);

    let indent = gutter::continuation(RESULT_MARK);
    let push_result = |lines: &mut Vec<Line<'static>>, text: String, first: bool, style: Style| {
        let mark = if first { RESULT_MARK } else { indent.as_str() };
        lines.extend(gutter::block(
            &[Line::from(Span::styled(text, style))],
            mark,
            result_style,
            width,
        ));
    };

    if entry.disposition == Some(OperationDisposition::Cancelled) {
        push_result(&mut lines, "cancelled".into(), false, result_style);
    }
    if let Some(elapsed) = entry.execution_elapsed(std::time::Instant::now()) {
        push_result(
            &mut lines,
            format!("execution {:.1}s", elapsed.as_secs_f64()),
            false,
            result_style,
        );
    }
    if entry.tool_name == "run_process" {
        if let Ok(call) = serde_json::from_str::<tool_content::ProcessInvocation>(&entry.tool_args)
        {
            push_result(
                &mut lines,
                format!("Program: {}", tool_content::process_word(&call.program)),
                false,
                result_style,
            );
            if call.args.is_empty() {
                push_result(&mut lines, "Arguments: (none)".into(), false, result_style);
            }
            for (index, arg) in call.args.iter().enumerate() {
                push_result(
                    &mut lines,
                    format!(
                        "Argument {}: {}",
                        index + 1,
                        tool_content::process_word(arg)
                    ),
                    false,
                    result_style,
                );
            }
        }
    } else if !entry.tool_args.is_empty() {
        for line in escape_plain_text(&args).split('\n') {
            push_result(&mut lines, line.to_string(), false, result_style);
        }
    }
    if entry.tool_done {
        if let Some(label) = tool_outcome_label(entry) {
            push_result(&mut lines, label.to_string(), true, result_style);
        }
        let diff = is_file_diff(entry);
        for (index, line) in entry.tool_output.split('\n').enumerate() {
            push_result(
                &mut lines,
                escape_plain_text(line),
                tool_outcome_label(entry).is_none() && index == 0,
                if diff {
                    diff_line_style(line, result_style)
                } else {
                    result_style
                },
            );
        }
    }
    let collapse = "(Ctrl+O to collapse)";
    if width >= RESULT_MARK.len() + collapse.len() {
        lines.push(Line::from(vec![
            Span::raw(gutter::continuation(RESULT_MARK)),
            Span::styled(collapse, dim),
        ]));
    }
    lines
}

/// True only for the visible, renderer-authored tool overflow hint.
pub(crate) fn tool_hint_at(
    cache: &render_cache::RenderCache,
    entries: &[Entry],
    details: bool,
    row: usize,
    col: usize,
) -> bool {
    let Some((entry_index, offset)) = cache.entry_at(row) else {
        return false;
    };
    let entry = &entries[entry_index];
    if entry.kind != Some(EntryKind::Tool) {
        return false;
    }
    if details {
        let hint = "(Ctrl+O to collapse)";
        let gutter_width = unicode_width::UnicodeWidthStr::width(RESULT_MARK);
        return cache.width() >= gutter_width + hint.len()
            && offset + 1 == cache.entry_len(entry_index)
            && (gutter_width..gutter_width + hint.len()).contains(&col);
    }
    tool_content::hint_rows(entry, cache.width())
        .into_iter()
        .any(|(line, from, to)| line == offset && (from..to).contains(&col))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod row_tests;
