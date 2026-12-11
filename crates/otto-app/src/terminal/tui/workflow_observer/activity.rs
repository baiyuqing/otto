//! Live activity of the selected step: transcript read state, fetch decision
//! and the Activity section of the step content.
use otto_runtime::{
    subagent::tasks::observed::{ObserverEntry, ObserverEntryKind},
    workflow::observer::{Node, StepTranscript, TranscriptState},
};
use ratatui::{
    style::{Color, Modifier, Style},
    text::Line,
};

use super::{
    Page,
    step::StepFetch,
    text::{fit, push_wrapped, text_lines},
};

/// Newest transcript entries that are rendered.
const MAX_ENTRIES: usize = 20;
/// Wrapped lines of one assistant entry before the `…` line.
const MAX_ASSISTANT_LINES: usize = 6;

/// Result of the last transcript request. It belongs to one (run, step); the
/// failure and not-found states also record the attempt that was selected when
/// they arrived.
#[derive(Default)]
pub(super) enum TranscriptRead {
    #[default]
    Idle,
    Loaded {
        run: String,
        step: String,
        transcript: Box<StepTranscript>,
    },
    Failed {
        run: String,
        step: String,
        attempt: u32,
        message: String,
    },
    NotFound {
        run: String,
        step: String,
        attempt: u32,
    },
}

/// What the Activity section shows for the selected step.
pub(super) enum ActivityView<'a> {
    Loading,
    Loaded(&'a StepTranscript),
    Failed(&'a str),
    Unavailable,
}

impl TranscriptRead {
    fn matches(&self, run: &str, step: &str) -> bool {
        match self {
            TranscriptRead::Idle => false,
            TranscriptRead::Loaded {
                run: r, step: s, ..
            }
            | TranscriptRead::Failed {
                run: r, step: s, ..
            }
            | TranscriptRead::NotFound {
                run: r, step: s, ..
            } => r == run && s == step,
        }
    }
}

/// A step has a transcript from its first attempt on, and approval steps
/// run no agent.
fn has_transcript(node: &Node) -> bool {
    node.kind != "approval" && node.attempt >= 1
}

impl Page {
    pub(crate) fn transcript_fetch(&self) -> StepFetch {
        let (Some((run, step)), Some(detail)) = (self.selected_step_key(), self.detail.as_ref())
        else {
            return StepFetch::None;
        };
        let Some(node) = self.selected_node(detail) else {
            return StepFetch::None;
        };
        if !has_transcript(node) {
            return StepFetch::None;
        }
        let (run, step) = (run.to_owned(), step.to_owned());
        let running = node.status == "running";
        let refresh = |run, step| {
            if running {
                StepFetch::Refresh { run, step }
            } else {
                StepFetch::None
            }
        };
        if !self.transcript_read.matches(&run, &step) {
            return StepFetch::Now { run, step };
        }
        match &self.transcript_read {
            TranscriptRead::Loaded { transcript, .. } if transcript.attempt == node.attempt => {
                refresh(run, step)
            }
            TranscriptRead::Failed { attempt, .. } if *attempt == node.attempt => {
                // A failed read is retried at the refresh interval.
                StepFetch::Refresh { run, step }
            }
            TranscriptRead::NotFound { attempt, .. } if *attempt == node.attempt => {
                refresh(run, step)
            }
            _ => StepFetch::Now { run, step },
        }
    }

    pub(crate) fn apply_transcript(
        &mut self,
        run: &str,
        step: &str,
        transcript: Option<StepTranscript>,
    ) {
        if self.selected_step_key() != Some((run, step)) {
            return;
        }
        let attempt = self.selected_attempt();
        let (run, step) = (run.to_owned(), step.to_owned());
        self.transcript_read = match transcript {
            Some(transcript) => TranscriptRead::Loaded {
                run,
                step,
                transcript: Box::new(transcript),
            },
            None => TranscriptRead::NotFound { run, step, attempt },
        };
    }

    pub(crate) fn set_transcript_error(&mut self, run: &str, step: &str, message: String) {
        if self.selected_step_key() != Some((run, step)) {
            return;
        }
        self.transcript_read = TranscriptRead::Failed {
            run: run.to_owned(),
            step: step.to_owned(),
            attempt: self.selected_attempt(),
            message,
        };
    }

    fn selected_attempt(&self) -> u32 {
        self.detail
            .as_ref()
            .and_then(|detail| self.selected_node(detail))
            .map_or(0, |node| node.attempt)
    }

    /// The Activity view of `node`, or `None` when the step has no transcript.
    /// A transcript of another attempt counts as not loaded.
    pub(super) fn activity_view(&self, node: &Node) -> Option<ActivityView<'_>> {
        if !has_transcript(node) {
            return None;
        }
        let key = self.selected_step_key();
        if key.is_none_or(|(run, step)| !self.transcript_read.matches(run, step)) {
            return Some(ActivityView::Loading);
        }
        Some(match &self.transcript_read {
            TranscriptRead::Loaded { transcript, .. } if transcript.attempt == node.attempt => {
                ActivityView::Loaded(transcript)
            }
            TranscriptRead::Failed {
                attempt, message, ..
            } if *attempt == node.attempt => ActivityView::Failed(message),
            TranscriptRead::NotFound { attempt, .. } if *attempt == node.attempt => {
                ActivityView::Unavailable
            }
            _ => ActivityView::Loading,
        })
    }
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn first_line(value: &str, max_width: usize) -> String {
    let line = text_lines(value, 1).into_iter().next().unwrap_or_default();
    fit(&line, max_width)
}

/// Appends the Activity section after the Error section of the step content.
pub(super) fn push_activity(
    out: &mut Vec<Line<'static>>,
    view: Option<ActivityView<'_>>,
    width: usize,
) {
    let Some(view) = view else {
        return;
    };
    out.push(Line::default());
    push_wrapped(
        out,
        &[(
            "Activity".to_owned(),
            Style::default().add_modifier(Modifier::BOLD),
        )],
        width,
    );
    let transcript = match view {
        ActivityView::Loading => {
            push_wrapped(out, &[("Loading activity…".to_owned(), dim())], width);
            return;
        }
        ActivityView::Failed(message) => {
            let text = format!("Activity unavailable: {}", fit(message, 160));
            push_wrapped(out, &[(text, Style::default().fg(Color::Red))], width);
            return;
        }
        ActivityView::Unavailable => {
            push_wrapped(out, &[("Transcript unavailable".to_owned(), dim())], width);
            return;
        }
        ActivityView::Loaded(transcript) => transcript,
    };
    if transcript.state == TranscriptState::Missing {
        push_wrapped(out, &[("Transcript unavailable".to_owned(), dim())], width);
        return;
    }
    let shown = transcript.entries.len().min(MAX_ENTRIES);
    if transcript.truncated || transcript.entries.len() > MAX_ENTRIES {
        push_wrapped(
            out,
            &[("earlier activity not shown".to_owned(), dim())],
            width,
        );
    }
    for entry in &transcript.entries[transcript.entries.len() - shown..] {
        push_entry(out, entry, width);
    }
}

fn push_entry(out: &mut Vec<Line<'static>>, entry: &ObserverEntry, width: usize) {
    match entry.kind {
        ObserverEntryKind::Assistant => push_assistant(out, &entry.text, width),
        ObserverEntryKind::Tool => push_tool(out, entry, width),
        ObserverEntryKind::Error => {
            let text = first_line(&entry.text, 400);
            push_wrapped(out, &[(text, Style::default().fg(Color::Red))], width);
        }
        ObserverEntryKind::System => {
            push_wrapped(out, &[(first_line(&entry.text, 400), dim())], width);
        }
    }
}

fn push_assistant(out: &mut Vec<Line<'static>>, text: &str, width: usize) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    for line in text_lines(text, MAX_ASSISTANT_LINES + 1) {
        push_wrapped(&mut lines, &[(line, Style::default())], width);
        if lines.len() > MAX_ASSISTANT_LINES {
            break;
        }
    }
    if lines.len() > MAX_ASSISTANT_LINES {
        lines.truncate(MAX_ASSISTANT_LINES);
        push_wrapped(&mut lines, &[("…".to_owned(), dim())], width);
    }
    out.extend(lines);
}

fn push_tool(out: &mut Vec<Line<'static>>, entry: &ObserverEntry, width: usize) {
    let mut call = format!("→ {}", fit(&entry.tool_name, 64));
    let args = first_line(&entry.tool_args, 400);
    if !args.trim().is_empty() {
        call.push(' ');
        call.push_str(&args);
    }
    push_wrapped(out, &[(call, Style::default())], width);
    if !entry.tool_done {
        let running = Style::default().fg(Color::Cyan);
        push_wrapped(out, &[("  … running".to_owned(), running)], width);
        return;
    }
    let (mark, color) = if entry.tool_error {
        ("✕", Color::Red)
    } else {
        ("✓", Color::Green)
    };
    push_wrapped(
        out,
        &[
            (format!("  {mark} "), Style::default().fg(color)),
            (first_line(&entry.tool_output, 400), Style::default()),
        ],
        width,
    );
}
