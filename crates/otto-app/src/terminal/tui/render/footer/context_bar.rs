//! The context-use indicator of the footer: an 8-cell bar and a percentage.
use otto_runtime::app::Info;
use ratatui::style::{Color, Style};

use super::{Segment, dim};
use crate::terminal::tui::layout::format_context_percentage;

const CELLS: usize = 8;
const FILLED: &str = "▰";
const EMPTY: &str = "▱";

/// Share of the context window used, in three levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    /// Below 70%.
    Low,
    /// 70% up to below 90%.
    High,
    /// 90% and above.
    Critical,
}

impl Level {
    /// Compares `input / window` against 70% and 90% in integer arithmetic.
    fn of(input: i64, window: i64) -> Self {
        let scaled = i128::from(input) * 100;
        let window = i128::from(window);
        if scaled >= window * 90 {
            Self::Critical
        } else if scaled >= window * 70 {
            Self::High
        } else {
            Self::Low
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Low => Color::Green,
            Self::High => Color::Yellow,
            Self::Critical => Color::Red,
        }
    }
}

/// What the footer knows about the context use.
enum Context {
    Known {
        filled: usize,
        level: Level,
    },
    /// The count is being recomputed (after a compaction or model switch).
    Pending,
    /// No report yet, or no window size.
    Unknown,
}

impl Context {
    fn of(info: &Info) -> Self {
        if info.context_input_tokens_pending {
            Self::Pending
        } else if info.context_input_tokens_present && info.context_window > 0 {
            let ratio = info.context_input_tokens as f64 / info.context_window as f64;
            Self::Known {
                filled: (ratio * CELLS as f64).round().clamp(0.0, CELLS as f64) as usize,
                level: Level::of(info.context_input_tokens, info.context_window),
            }
        } else {
            Self::Unknown
        }
    }
}

/// The bar, a space and the percentage text, as styled segments.
pub(super) fn segments(info: &Info) -> Vec<Segment> {
    let context = Context::of(info);
    let (filled, style, percent) = match context {
        Context::Known { filled, level } => (
            filled,
            Style::default().fg(level.color()),
            format_context_percentage(info.context_input_tokens, info.context_window),
        ),
        Context::Pending => (0, dim(), "?%".to_string()),
        Context::Unknown => (0, dim(), "—".to_string()),
    };
    let mut out = Vec::new();
    if filled > 0 {
        out.push(Segment::new(FILLED.repeat(filled), style));
    }
    if filled < CELLS {
        out.push(Segment::new(EMPTY.repeat(CELLS - filled), dim()));
    }
    out.push(Segment::new(" ", Style::default()));
    out.push(Segment::new(percent, style));
    out
}
