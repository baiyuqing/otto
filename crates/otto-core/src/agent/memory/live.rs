//! Ephemeral recall display, not evidence of provider delivery.

use super::Record;
use crate::agent::redactor::Redactor;

/// A sink for one foreground turn, never the runtime event sink.
pub type RecallSink<'a> = &'a mut (dyn FnMut(LiveRecall) + Send);

/// Deliberately has no wire or persistence representation.
#[derive(Clone, PartialEq, Eq)]
pub struct LiveRecall {
    /// The persisted user message this projection belongs to.
    pub message_id: String,
    pub outcome: RecallOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecallOutcome {
    NotRun,
    Failed,
    Returned(Vec<RecallRow>),
}

#[derive(Clone, PartialEq, Eq)]
pub struct RecallRow {
    pub standing: bool,
    /// No title or body from an external memory provider is displayed.
    pub text: Option<RecallText>,
}

impl RecallRow {
    pub(in crate::agent) fn for_local_display(
        record: &Record,
        redactor: &Redactor,
        show_text: bool,
    ) -> Self {
        Self {
            standing: record.standing,
            text: if show_text {
                RecallText::from_record(record, redactor)
            } else {
                None
            },
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RecallText {
    title: String,
    body: String,
}

impl RecallText {
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub(in crate::agent) fn from_record(record: &Record, redactor: &Redactor) -> Option<Self> {
        // Redact before excerpting so a secret cannot be split across the
        // title/body cutoff. Check again after transforming terminal controls.
        let body = redactor.redact_local_recall(&record.text)?;
        let body: String = body.chars().map(terminal_char).collect();
        let body = redactor.redact_local_recall(&body)?;
        let title = body.lines().map(str::trim).find(|line| !line.is_empty())?;
        Some(Self {
            title: excerpt(title, 96),
            body: excerpt(body.trim(), 1600),
        })
    }
}

fn excerpt(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn terminal_char(ch: char) -> char {
    match ch {
        '\n' => '\n',
        '\t' => ' ',
        ch if ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
        {
            '�'
        }
        ch => ch,
    }
}

impl std::fmt::Debug for LiveRecall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveRecall")
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for RecallRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecallRow")
            .field("standing", &self.standing)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
