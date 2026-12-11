//! Text helpers of the workflow page: sanitizing of untrusted strings, positioned
//! output, wrapping, list, duration and clock formatting, status glyph and color.
use chrono::{DateTime, Datelike, FixedOffset, Local, Timelike, Utc};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Characters of one server-supplied field that are processed at most.
pub(super) const MAX_FIELD_CHARS: usize = 4_096;
/// Items of a needs/blocks list that are rendered before a summary.
const MAX_LIST_ITEMS: usize = 64;

/// Replaces control characters (including ESC, CR, tab) and Unicode line and
/// bidirectional controls with a space.
pub(super) fn clean_char(ch: char) -> char {
    match ch {
        c if c.is_control() => ' ',
        '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}'
        | '\u{feff}' => ' ',
        c => c,
    }
}

/// Single-line text of at most `max_width` terminal columns, ending in `…`
/// when the value was shortened.
pub(super) fn fit(value: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut width = 0usize;
    let mut truncated = false;
    for (n, ch) in value.chars().enumerate() {
        let ch = clean_char(ch);
        let w = ch.width().unwrap_or(0);
        if n >= MAX_FIELD_CHARS || width + w > max_width {
            truncated = true;
            break;
        }
        out.push(ch);
        width += w;
    }
    if truncated {
        while width + 1 > max_width {
            match out.pop() {
                Some(ch) => width -= ch.width().unwrap_or(0),
                None => break,
            }
        }
        if max_width > 0 {
            out.push('…');
        }
    }
    out
}

/// Pads `value` with spaces to `width` terminal columns.
pub(super) fn pad(value: &str, width: usize) -> String {
    let used = UnicodeWidthStr::width(value);
    format!("{value}{}", " ".repeat(width.saturating_sub(used)))
}

/// Splits a multi-line field on `\n`; each line is sanitized. At most
/// `MAX_FIELD_CHARS` characters and `max_lines` lines are processed.
pub(super) fn text_lines(value: &str, max_lines: usize) -> Vec<String> {
    let capped: String = value.chars().take(MAX_FIELD_CHARS).collect();
    capped
        .split('\n')
        .take(max_lines)
        .map(|line| {
            let line: String = line.chars().map(clean_char).collect();
            line.trim_end().to_owned()
        })
        .collect()
}

/// Draws one styled line at `(x, y)` relative to `area`, clipped to `area`.
/// Span contents are sanitized here as a last defense.
pub(super) fn put_line(
    frame: &mut Frame<'_>,
    area: Rect,
    x: u16,
    y: u16,
    spans: Vec<Span<'static>>,
) {
    if x >= area.width || y >= area.height {
        return;
    }
    let rect = Rect::new(
        area.x.saturating_add(x),
        area.y.saturating_add(y),
        area.width - x,
        1,
    );
    let spans: Vec<Span<'static>> = spans
        .into_iter()
        .map(|span| {
            let content: String = span.content.chars().map(clean_char).collect();
            Span::styled(content, span.style)
        })
        .collect();
    frame.render_widget(Paragraph::new(Line::from(spans)), rect);
}

pub(super) fn put_style(
    frame: &mut Frame<'_>,
    area: Rect,
    x: u16,
    y: u16,
    text: &str,
    style: Style,
) {
    put_line(
        frame,
        area,
        x,
        y,
        vec![Span::styled(text.to_owned(), style)],
    );
}

pub(super) fn put(
    frame: &mut Frame<'_>,
    area: Rect,
    x: u16,
    y: u16,
    text: &str,
    color: Color,
    bold: bool,
) {
    let mut style = Style::default().fg(color);
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    put_style(frame, area, x, y, text, style);
}

/// Greedy wrap of styled segments to `width` terminal columns. A segment may
/// continue on the next line; characters are never dropped.
pub(super) fn wrap(segments: &[(String, Style)], width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for (text, style) in segments {
        let mut buf = String::new();
        for ch in text.chars().map(clean_char) {
            let w = ch.width().unwrap_or(0);
            if used > 0 && used + w > width {
                if !buf.is_empty() {
                    current.push(Span::styled(std::mem::take(&mut buf), *style));
                }
                lines.push(Line::from(std::mem::take(&mut current)));
                used = 0;
            }
            buf.push(ch);
            used += w;
        }
        if !buf.is_empty() {
            current.push(Span::styled(buf, *style));
        }
    }
    if !current.is_empty() {
        lines.push(Line::from(current));
    }
    lines
}

/// Appends the wrapped segments; an empty input still yields one empty line.
pub(super) fn push_wrapped(
    out: &mut Vec<Line<'static>>,
    segments: &[(String, Style)],
    width: usize,
) {
    let lines = wrap(segments, width);
    if lines.is_empty() {
        out.push(Line::default());
    } else {
        out.extend(lines);
    }
}

/// Segments `glyph id, glyph id, ...` for `(status, id)` pairs, each item in its
/// status color. More than `MAX_LIST_ITEMS` items end in a count.
pub(super) fn item_segments<'a>(
    items: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<(String, Style)> {
    let mut out = Vec::new();
    let mut hidden = 0usize;
    for (n, (status, id)) in items.into_iter().enumerate() {
        if n >= MAX_LIST_ITEMS {
            hidden += 1;
            continue;
        }
        if n > 0 {
            out.push((", ".to_owned(), Style::default()));
        }
        out.push((
            format!("{} {}", status_glyph(status), fit(id, 128)),
            Style::default().fg(status_color(status)),
        ));
    }
    if hidden > 0 {
        out.push((
            format!(", … +{hidden} more"),
            Style::default().fg(Color::DarkGray),
        ));
    }
    out
}

// Project the recorded step status; dependencies never advance a node's status.
pub(super) fn status_glyph(status: &str) -> &'static str {
    match status {
        "pending" => "○",
        "ready" => "◌",
        "running" => "▶",
        "waiting" => "◇",
        "succeeded" => "✓",
        "failed" => "✕",
        "canceled" => "⊘",
        "interrupted" => "!",
        _ => "?",
    }
}

pub(super) fn status_color(status: &str) -> Color {
    match status {
        "succeeded" => Color::Green,
        "failed" => Color::Red,
        "running" => Color::Cyan,
        "waiting" => Color::Yellow,
        "ready" => Color::Blue,
        "pending" => Color::Gray,
        "canceled" => Color::DarkGray,
        "interrupted" => Color::Magenta,
        _ => Color::White,
    }
}

pub(super) fn status_style(status: &str) -> Style {
    Style::default().fg(status_color(status))
}

/// `12s`, `4m50s`, `1h02m`.
pub(super) fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3_600, secs % 3_600 / 60)
    }
}

/// Target offset and current time used to format RFC 3339 timestamps. Tests
/// construct it with a fixed offset.
#[derive(Clone, Copy, Debug)]
pub(super) struct Clock {
    pub(super) offset: FixedOffset,
    pub(super) now: DateTime<Utc>,
}

impl Clock {
    pub(super) fn system() -> Self {
        Self {
            offset: *Local::now().offset(),
            now: Utc::now(),
        }
    }

    fn parse(&self, raw: &str) -> Option<DateTime<FixedOffset>> {
        if raw.len() > 64 {
            return None;
        }
        DateTime::parse_from_rfc3339(raw)
            .ok()
            .map(|time| time.with_timezone(&self.offset))
    }

    /// `HH:MM:SS` on the current local date, otherwise `MM-DD HH:MM`.
    pub(super) fn short(&self, raw: &str) -> Option<String> {
        let time = self.parse(raw)?;
        let today = self.now.with_timezone(&self.offset).date_naive();
        Some(if time.date_naive() == today {
            format!(
                "{:02}:{:02}:{:02}",
                time.hour(),
                time.minute(),
                time.second()
            )
        } else {
            format!(
                "{:02}-{:02} {:02}:{:02}",
                time.month(),
                time.day(),
                time.hour(),
                time.minute()
            )
        })
    }

    /// `YYYY-MM-DD HH:MM:SS` in the target offset.
    pub(super) fn full(&self, raw: &str) -> Option<String> {
        let time = self.parse(raw)?;
        Some(format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.year(),
            time.month(),
            time.day(),
            time.hour(),
            time.minute(),
            time.second()
        ))
    }
}
