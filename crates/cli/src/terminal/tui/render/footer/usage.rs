//! Cumulative session usage, independent of the current prompt's context size.
use super::{Segment, dim};
use crate::terminal::tui::app::App;
use crate::terminal::tui::layout::{format_cache_hit_rate, format_token_count};
use unicode_width::UnicodeWidthStr;

pub(super) fn segments(app: &App, width: u16) -> Vec<Segment> {
    let (input, output, cached) = match app.info.recorded_usage {
        Some(usage) => (
            usage.total.input,
            usage.total.output,
            usage.cached_input_tokens,
        ),
        None => (
            app.usage.input_tokens,
            app.usage.output_tokens,
            (app.cache_breakdown_complete == Some(true)).then_some(app.usage.cached_input_tokens),
        ),
    };
    let rate = cached
        .and_then(|cached| format_cache_hit_rate(cached, input))
        .unwrap_or_else(|| "—".into());
    let text = format!(
        "Usage in {} out {} Cache {rate}",
        format_token_count(input),
        format_token_count(output),
    );
    let text = if UnicodeWidthStr::width(text.as_str()) > usize::from(width) {
        // Even extreme i64 totals retain both counts and the cache rate at 40 columns.
        format!("Usage ↓{input:.1e} ↑{output:.1e} Cache {rate}")
    } else {
        text
    };
    vec![Segment::new(text, dim())]
}

pub(super) fn breakdown(app: &App) -> Option<String> {
    app.info.recorded_usage.map(|usage| {
        format!(
            "Main ↓{} ↑{} · Sub ↓{} ↑{} · Other ↓{} ↑{}",
            format_token_count(usage.main.input),
            format_token_count(usage.main.output),
            format_token_count(usage.children.input),
            format_token_count(usage.children.output),
            format_token_count(usage.other.input),
            format_token_count(usage.other.output),
        )
    })
}
