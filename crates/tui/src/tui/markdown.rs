//! Safe, viewport-aware adapter around the pinned tui-markdown renderer.
//!
//! Decoded parser events are escaped *before* table layout (entities can decode
//! controls). Output is owned for the transcript cache and checked once more at
//! the terminal boundary. No ANSI renderer or general-renderer fallback lives here.

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Text;
use tui_markdown::StyleSheet;

use super::layout::{escape_plain_text, escape_single_line_text};

mod code_block;
mod compatibility;

#[derive(Clone)]
struct Theme;

impl StyleSheet for Theme {
    fn heading(&self, level: u8) -> Style {
        Style::new()
            .fg(if level <= 2 { Color::Cyan } else { Color::Blue })
            .add_modifier(Modifier::BOLD)
    }

    fn heading_marker(&self, _: u8) -> &str {
        ""
    }

    fn code(&self) -> Style {
        Style::new().fg(Color::Yellow)
    }

    fn code_block_fence(&self) -> &str {
        code_block::FENCE
    }

    fn link(&self) -> Style {
        Style::new()
            .fg(Color::Cyan)
            .add_modifier(Modifier::UNDERLINED)
    }

    fn blockquote(&self) -> Style {
        Style::new().add_modifier(Modifier::DIM)
    }
}

/// `width` is the available text columns, excluding the transcript gutter.
/// Tables reflow here; ordinary text is wrapped once by the gutter. Tables
/// whose minimum geometry exceeds the viewport degrade to ordinary wrapping.
pub(super) fn render(source: &str, width: usize) -> Text<'static> {
    let parser = Parser::new_ext(
        source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS,
    );
    let mut autolink = false;
    let mut auto_urls = Vec::new();
    let events = compatibility::events(source, parser.into_offset_iter())
        .into_iter()
        .map(sanitize_event)
        .filter(|event| match event {
            Event::Start(Tag::Link {
                link_type: pulldown_cmark::LinkType::Autolink | pulldown_cmark::LinkType::Email,
                dest_url,
                ..
            }) => {
                autolink = true;
                auto_urls.push(dest_url.to_string());
                false
            }
            Event::End(pulldown_cmark::TagEnd::Link) if autolink => {
                autolink = false;
                false
            }
            _ => true,
        });
    let options =
        tui_markdown::Options::new(Theme).table_width(width.min(u16::MAX as usize) as u16);
    let mut text = options.render_events(events);
    text.lines = code_block::rewrite(text.lines, width);
    for line in &mut text.lines {
        // Quote prefixes can merge with their body span. Only quote-styled
        // lines qualify, so literal `>` in paragraphs/code remains untouched.
        let mut prefix = true;
        let mut converted = false;
        for span in &mut line.spans {
            // Gutter wrapping reconstructs lines, so retain inherited styles
            // on each span as well as the library's original line.
            span.style = line.style.patch(span.style);
            if prefix
                && line
                    .style
                    .patch(span.style)
                    .add_modifier
                    .contains(Modifier::DIM)
                && span.content.starts_with('>')
            {
                let count = span.content.chars().take_while(|&c| c == '>').count();
                let rest_empty = span.content.len() == count;
                span.content = format!("{}{}", "│".repeat(count), &span.content[count..]).into();
                converted = true;
                // One span per quote level, then a separator span: keep
                // converting until a span holds more than quote markers.
                prefix = rest_empty;
            } else if !span.content.trim().is_empty() || converted {
                // Text, or the space after the last marker: the prefix ends,
                // so a literal `>` in the body stays untouched.
                prefix = false;
            }
            if auto_urls.iter().any(|url| {
                url == span.content.as_ref()
                    || url.strip_prefix("mailto:") == Some(span.content.as_ref())
            }) {
                span.style = span.style.patch(Theme.link());
            }
            span.content = escape_plain_text(&span.content).into();
        }
    }
    text
}

fn clean(text: CowStr<'_>) -> CowStr<'static> {
    escape_plain_text(&text).into()
}

fn single(text: CowStr<'_>) -> CowStr<'static> {
    escape_single_line_text(&text).into()
}

fn sanitize_event(event: Event<'_>) -> Event<'static> {
    match event {
        Event::Text(text) => Event::Text(clean(text)),
        Event::Code(text) => Event::Code(clean(text)),
        Event::Html(text) => Event::Html(clean(text)),
        Event::InlineHtml(text) => Event::InlineHtml(clean(text)),
        Event::InlineMath(text) => Event::InlineMath(clean(text)),
        Event::DisplayMath(text) => Event::DisplayMath(clean(text)),
        Event::FootnoteReference(text) => Event::FootnoteReference(single(text)),
        Event::Start(tag) => Event::Start(match tag {
            Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            } => Tag::Link {
                link_type,
                dest_url: single(dest_url),
                title: single(title),
                id: single(id),
            },
            Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            } => Tag::Image {
                link_type,
                dest_url: single(dest_url),
                title: single(title),
                id: single(id),
            },
            Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Fenced(info)) => {
                Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Fenced(single(info)))
            }
            Tag::FootnoteDefinition(label) => Tag::FootnoteDefinition(single(label)),
            other => other.into_static(),
        }),
        other => other.into_static(),
    }
}

#[cfg(test)]
mod adapter_tests;
#[cfg(test)]
mod tests;
