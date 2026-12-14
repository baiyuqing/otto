//! Markdown -> ratatui `Text` renderer, built on `pulldown_cmark`.
//!
//! This renderer walks `pulldown_cmark::Event`s and builds
//! `ratatui::text::{Line, Span}` values directly, so there is no ANSI string
//! for a hostile document to smuggle codes through: a `Span`'s content is never
//! interpreted as an escape sequence by ratatui, only printed literally by the
//! crossterm backend. An output-side SGR allowlist would have nothing to filter
//! here, so there is none.
//!
//! Every literal piece of text (paragraph text, code spans, and raw HTML, which
//! is treated as literal text rather than interpreted) is run through
//! [`super::layout::escape_plain_text`] before it becomes a `Span`, so a raw
//! control byte embedded in model or tool output can never reach the terminal
//! as a real escape sequence via `crossterm::style::Print`. See
//! `tests::malicious_documents_lose_no_raw_controls` for that check.
//!
//! A heading is shown bold and colored on its own line, without its `#`
//! markers. The parser does not recognise `**` next to CJK punctuation as
//! strong text, so `Renderer::flush_run` pairs such leftover `**` itself.
//!
//! No syntax highlighting for fenced code blocks (language tag is
//! shown in a visible boundary, content is a flat color), no hanging
//! indent for a list item's second line, and heading levels collapse to two
//! colors instead of a full per-level theme. All three are cosmetic;
//! upgrade path is widening `heading_color`/`code_style` or adding a real
//! highlighter crate if a user reports the plain output as hard to scan.

use std::mem;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use unicode_width::UnicodeWidthStr;

use super::layout::{escape_plain_text, escape_single_line_text};

/// Renders `source` (untrusted markdown from the model or a tool) as a
/// `ratatui` `Text`. Line-wrapping to the terminal width is left to
/// `Paragraph::wrap`, matching how the rest of the transcript is drawn.
pub fn render(source: &str) -> Text<'static> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut renderer = Renderer::default();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            // A `**` is a delimiter only when it is literally `**` in the
            // source. An entity makes the source slice differ from the text.
            // The range of an escaped character excludes its backslash, so
            // the slice equals the text and the escape is found by looking
            // at the backslashes before the range.
            Event::Text(text) if renderer.pairs_bold_delimiters() => {
                let literal_in_source = source
                    .get(range.clone())
                    .is_some_and(|slice| slice == &*text)
                    && !is_escaped(source, range.start);
                renderer.push_run(&text, literal_in_source);
            }
            other => {
                renderer.flush_run();
                renderer.event(other);
            }
        }
    }
    renderer.flush_run();
    renderer.finish()
}

/// Whether the byte at `index` of `source` follows an odd number of
/// backslashes, so a backslash escape consumed the byte before it.
fn is_escaped(source: &str, index: usize) -> bool {
    let backslashes = source.as_bytes()[..index]
        .iter()
        .rev()
        .take_while(|byte| **byte == b'\\')
        .count();
    backslashes % 2 == 1
}

struct LinkState {
    url: String,
    text: String,
}

#[derive(Default)]
struct TableState {
    alignments: Vec<Alignment>,
    rows: Vec<Vec<String>>,
    current_row: Vec<String>,
    current_cell: String,
}

#[derive(Default)]
struct Renderer {
    lines: Vec<Line<'static>>,
    current: Vec<Span<'static>>,
    style_stack: Vec<Style>,
    list_stack: Vec<Option<u64>>,
    blockquote_depth: usize,
    /// Prefix (blockquote markers and/or a list bullet plus indent) to
    /// insert before the first span of the next line, consumed on first use
    /// except inside a code block, where it is re-armed after every line so
    /// a blockquote marker keeps applying to a fenced block quoted inline.
    next_prefix: Option<String>,
    in_code_block: bool,
    link: Vec<LinkState>,
    table: Option<TableState>,
    /// Consecutive `Event::Text` texts of the current inline container, each
    /// with whether its `**` may count as a delimiter. See `flush_run`.
    run: Vec<(String, bool)>,
}

impl Renderer {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text),
            Event::Code(text) => self.code(&text),
            // Raw HTML is never interpreted, only shown as literal escaped
            // text: interpreting it would defeat the point of escaping.
            Event::Html(text) | Event::InlineHtml(text) => self.text(&text),
            // Math is not enabled in `Options`, so these never fire from our
            // parser; fold them to plain text defensively rather than panic.
            Event::InlineMath(text) | Event::DisplayMath(text) => self.text(&text),
            Event::FootnoteReference(label) => self.text(&format!("[^{label}]")),
            Event::SoftBreak => self.soft_break(),
            Event::HardBreak => self.hard_break(),
            Event::Rule => self.rule(),
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                self.append(marker.to_string(), Style::new());
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph | Tag::HtmlBlock => self.begin_block(),
            Tag::Heading { level, .. } => {
                self.begin_block();
                self.style_stack.push(
                    Style::new()
                        .add_modifier(Modifier::BOLD)
                        .fg(heading_color(level)),
                );
            }
            Tag::BlockQuote(_) => {
                self.flush_line();
                self.blockquote_depth += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush_line();
                self.in_code_block = true;
                self.next_prefix = Some(self.quote_prefix());
                let language = match kind {
                    CodeBlockKind::Fenced(lang) => escape_single_line_text(&lang),
                    CodeBlockKind::Indented => String::new(),
                };
                self.lines.push(Line::styled(
                    format!("{}┌─ {language}", self.quote_prefix())
                        .trim_end()
                        .to_owned(),
                    Style::new().fg(Color::DarkGray),
                ));
            }
            Tag::List(start) => {
                self.flush_line();
                self.list_stack.push(start);
            }
            Tag::Item => {
                self.flush_line();
                let marker = match self.list_stack.last_mut() {
                    Some(Some(number)) => {
                        let text = format!("{number}. ");
                        *number += 1;
                        text
                    }
                    Some(None) => "- ".to_string(),
                    None => String::new(),
                };
                let indent = "  ".repeat(self.list_stack.len().saturating_sub(1));
                self.next_prefix = Some(format!("{}{indent}{marker}", self.quote_prefix()));
            }
            Tag::FootnoteDefinition(label) => {
                self.begin_block();
                self.append(format!("[^{}]: ", escape_plain_text(&label)), Style::new());
            }
            Tag::Table(alignments) => {
                self.flush_line();
                self.table = Some(TableState {
                    alignments,
                    ..Default::default()
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.current_row.clear();
                }
            }
            Tag::TableCell => {
                if let Some(table) = &mut self.table {
                    table.current_cell.clear();
                }
            }
            Tag::Emphasis => self
                .style_stack
                .push(Style::new().add_modifier(Modifier::ITALIC)),
            Tag::Strong => self
                .style_stack
                .push(Style::new().add_modifier(Modifier::BOLD)),
            Tag::Strikethrough => self
                .style_stack
                .push(Style::new().add_modifier(Modifier::CROSSED_OUT)),
            Tag::Link { dest_url, .. } => {
                self.style_stack.push(
                    Style::new()
                        .add_modifier(Modifier::UNDERLINED)
                        .fg(Color::Cyan),
                );
                self.link.push(LinkState {
                    url: dest_url.to_string(),
                    text: String::new(),
                });
            }
            Tag::Image { dest_url, .. } => {
                self.link.push(LinkState {
                    url: dest_url.to_string(),
                    text: String::new(),
                });
                self.append("[image: ".to_string(), Style::new());
            }
            // Superscript/Subscript (no terminal rendering), the definition-list
            // tags, and metadata blocks all require `Options` flags this
            // renderer does not enable, so pulldown-cmark never emits them.
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock | TagEnd::FootnoteDefinition => {
                self.flush_line();
                self.blank_line();
            }
            TagEnd::Heading(_) => {
                self.style_stack.pop();
                self.flush_line();
                self.blank_line();
            }
            TagEnd::BlockQuote(_) => {
                self.flush_line();
                self.blockquote_depth = self.blockquote_depth.saturating_sub(1);
                if self.blockquote_depth == 0 {
                    self.blank_line();
                }
            }
            TagEnd::CodeBlock => {
                self.flush_line();
                self.in_code_block = false;
                self.lines.push(Line::styled(
                    format!("{}└─", self.quote_prefix()),
                    Style::new().fg(Color::DarkGray),
                ));
                self.next_prefix = None;
                self.blank_line();
            }
            TagEnd::List(_) => {
                self.list_stack.pop();
                if self.list_stack.is_empty() {
                    self.blank_line();
                }
            }
            TagEnd::Item => self.flush_line(),
            TagEnd::Table => self.finish_table(),
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    let row = mem::take(&mut table.current_row);
                    table.rows.push(row);
                }
            }
            TagEnd::TableCell => {
                if let Some(table) = &mut self.table {
                    let cell = mem::take(&mut table.current_cell);
                    table.current_row.push(cell);
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.style_stack.pop();
            }
            TagEnd::Link => {
                self.style_stack.pop();
                if let Some(link) = self.link.pop()
                    && !link.url.is_empty()
                    && link.url != link.text
                {
                    self.append(
                        format!(" ({})", escape_single_line_text(&link.url)),
                        Style::new().add_modifier(Modifier::DIM),
                    );
                }
            }
            TagEnd::Image => {
                self.link.pop();
                self.append("]".to_string(), Style::new());
            }
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if self.in_code_block {
            self.push_code_text(text);
            return;
        }
        if let Some(link) = self.link.last_mut() {
            link.text.push_str(text);
        }
        let style = self.current_style();
        self.append(escape_plain_text(text), style);
    }

    /// Whether ordinary text may have unmatched `**` paired into bold: not in
    /// a code block, a link or image, or a table cell (a plain padded string).
    fn pairs_bold_delimiters(&self) -> bool {
        !self.in_code_block && self.link.is_empty() && self.table.is_none()
    }

    fn push_run(&mut self, text: &str, delimiters_allowed: bool) {
        self.run.push((text.to_string(), delimiters_allowed));
    }

    /// Renders the buffered run of text events, rendering the text between a
    /// pair of `**` bold when the parser left both literal. The parser follows
    /// the CommonMark flanking rules, which do not treat CJK punctuation as a
    /// word boundary, so it leaves the `**` of `**结论：**正文` as text.
    ///
    /// A run is the consecutive `Event::Text` events of one inline container.
    /// Any other event (inline code, a soft or hard break, a tag, inline HTML)
    /// ends it, and a pair never spans two runs: a `**` before and a
    /// `**` after an inline code span stay literal because the code splits the
    /// run.
    ///
    /// An opening `**` needs a following non-whitespace character, a closing
    /// `**` a preceding one, and the content between them must be non-empty.
    /// The first valid opener pairs with the next valid closer. Any other `**`
    /// stays literal, as does every `**` of a piece whose source text differs
    /// from its text.
    fn flush_run(&mut self) {
        if self.run.is_empty() {
            return;
        }
        let run = mem::take(&mut self.run);
        // The parser may emit each `*` as its own text event, so delimiters
        // are searched in the joined text. `literal[i]` is whether byte `i`
        // came from a piece whose source text equals its text.
        let mut joined = String::new();
        let mut literal = Vec::new();
        for (text, allowed) in &run {
            joined.push_str(text);
            literal.resize(joined.len(), *allowed);
        }
        let mut delimiters = Vec::new();
        let mut from = 0;
        while let Some(found) = joined[from..].find("**") {
            let at = from + found;
            if literal[at] && literal[at + 1] {
                delimiters.push(at);
            }
            from = at + 2;
        }
        let can_open = |at: usize| {
            joined[at + 2..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace())
        };
        let can_close = |at: usize| {
            joined[..at]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_whitespace())
        };
        let mut pairs = Vec::new();
        let mut open: Option<usize> = None;
        for &at in &delimiters {
            match open {
                None if can_open(at) => open = Some(at),
                Some(start) if at > start + 2 && can_close(at) => {
                    pairs.push((start, at));
                    open = None;
                }
                _ => {}
            }
        }
        let plain = self.current_style();
        let bold = plain.add_modifier(Modifier::BOLD);
        let mut position = 0;
        for (start, end) in pairs {
            self.append_text(&joined[position..start], plain);
            self.append_text(&joined[start + 2..end], bold);
            position = end + 2;
        }
        self.append_text(&joined[position..], plain);
    }

    fn append_text(&mut self, text: &str, style: Style) {
        if !text.is_empty() {
            self.append(escape_plain_text(text), style);
        }
    }

    fn code(&mut self, text: &str) {
        if let Some(link) = self.link.last_mut() {
            link.text.push_str(text);
        }
        self.append(escape_plain_text(text), code_style().bg(Color::DarkGray));
    }

    fn push_code_text(&mut self, text: &str) {
        let style = code_style();
        for chunk in text.split_inclusive('\n') {
            let line = chunk.strip_suffix('\n').unwrap_or(chunk);
            // Even an empty source line needs a span, otherwise flush_line
            // would drop it. Preserve indentation and consecutive blank rows.
            self.append(escape_plain_text(line), style);
            if chunk.ends_with('\n') {
                self.flush_line();
            }
        }
    }

    fn soft_break(&mut self) {
        self.append(" ".to_string(), Style::new());
    }

    fn hard_break(&mut self) {
        if let Some(table) = &mut self.table {
            table.current_cell.push(' ');
            return;
        }
        self.flush_line();
    }

    fn rule(&mut self) {
        self.flush_line();
        self.lines.push(Line::styled(
            "-".repeat(40),
            Style::new().add_modifier(Modifier::DIM),
        ));
        self.blank_line();
    }

    fn finish_table(&mut self) {
        let Some(table) = self.table.take() else {
            return;
        };
        if table.rows.is_empty() {
            return;
        }
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0usize; columns];
        for row in &table.rows {
            for (index, cell) in row.iter().enumerate() {
                widths[index] = widths[index].max(cell.width());
            }
        }
        let border = |left: char, join: &str, right: char| {
            let segments = widths
                .iter()
                .map(|width| "─".repeat(width + 2))
                .collect::<Vec<_>>();
            Line::styled(
                format!("{left}{}{right}", segments.join(join)),
                Style::new().fg(Color::DarkGray),
            )
        };
        self.lines.push(border('┌', "┬", '┐'));
        for (row_index, row) in table.rows.iter().enumerate() {
            let mut spans = vec![Span::raw("│ ")];
            let style = if row_index == 0 {
                Style::new().add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            for (index, width) in widths.iter().enumerate() {
                let cell = row.get(index).map(String::as_str).unwrap_or("");
                let alignment = table
                    .alignments
                    .get(index)
                    .copied()
                    .unwrap_or(Alignment::None);
                spans.push(Span::styled(pad_cell(cell, *width, alignment), style));
                spans.push(Span::raw(if index + 1 < columns {
                    " │ "
                } else {
                    " │"
                }));
            }
            self.lines.push(Line::from(spans));
            if row_index == 0 {
                self.lines.push(border('├', "┼", '┤'));
            }
        }
        self.lines.push(border('└', "┴", '┘'));
        self.blank_line();
    }

    /// Arms `next_prefix` with the blockquote markers alone, when nothing
    /// more specific (a list item's bullet) has already armed it.
    fn begin_block(&mut self) {
        if self.next_prefix.is_none() && self.blockquote_depth > 0 {
            self.next_prefix = Some(self.quote_prefix());
        }
    }

    fn quote_prefix(&self) -> String {
        "│ ".repeat(self.blockquote_depth)
    }

    fn current_style(&self) -> Style {
        self.style_stack
            .iter()
            .fold(Style::new(), |acc, s| acc.patch(*s))
    }

    /// Routes already-escaped content either into the table cell currently
    /// being built, or onto the transcript as a styled span.
    fn append(&mut self, content: String, style: Style) {
        if let Some(table) = &mut self.table {
            table.current_cell.push_str(&content);
            return;
        }
        if self.current.is_empty()
            && let Some(prefix) = self.next_prefix.take()
            && !prefix.is_empty()
        {
            self.current.push(Span::raw(prefix));
        }
        self.current.push(Span::styled(content, style));
    }

    fn flush_line(&mut self) {
        if self.current.is_empty() {
            return;
        }
        let spans = mem::take(&mut self.current);
        self.lines.push(Line::from(spans));
        if self.in_code_block {
            self.next_prefix = Some(self.quote_prefix());
        }
    }

    fn blank_line(&mut self) {
        self.flush_line();
        if !self.lines.is_empty()
            && !matches!(self.lines.last(), Some(line) if line.spans.is_empty())
        {
            self.lines.push(Line::default());
        }
    }

    fn finish(mut self) -> Text<'static> {
        self.flush_line();
        while matches!(self.lines.last(), Some(line) if line.spans.is_empty()) {
            self.lines.pop();
        }
        Text::from(self.lines)
    }
}

fn heading_color(level: HeadingLevel) -> Color {
    match level {
        HeadingLevel::H1 | HeadingLevel::H2 => Color::Cyan,
        _ => Color::Blue,
    }
}

fn code_style() -> Style {
    Style::new().fg(Color::Yellow)
}

fn pad_cell(content: &str, width: usize, alignment: Alignment) -> String {
    let pad = width.saturating_sub(content.width());
    match alignment {
        Alignment::Right => format!("{}{content}", " ".repeat(pad)),
        Alignment::Center => {
            let left = pad / 2;
            let right = pad - left;
            format!("{}{content}{}", " ".repeat(left), " ".repeat(right))
        }
        Alignment::Left | Alignment::None => format!("{content}{}", " ".repeat(pad)),
    }
}

#[cfg(test)]
mod tests;
