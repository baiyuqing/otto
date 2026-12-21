//! TUI-only approval projection. Stored messages and approval decisions are untouched.
use otto_core::approval::{ApplicationState, Request, State};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use serde_json::Value;

use super::{entries::Entry, gutter, layout::escape_plain_text};

/// Automatic grants need no transcript card; application problems remain visible.
/// Keep the entry internally so late/stale events cannot resurrect old prompts.
pub(super) fn hidden(request: &Request) -> bool {
    request.state == State::Approved
        && request
            .decision
            .as_ref()
            .is_some_and(|decision| decision.transport == "auto-mode")
        && !matches!(
            request.application,
            ApplicationState::Failed | ApplicationState::Unknown
        )
}

/// An approval has one display identity, even when its decision/application changes.
pub(super) fn upsert(entries: &mut Vec<Entry>, request: &Request) {
    if let Some(entry) = entries.iter_mut().find(|entry| {
        entry
            .approval
            .as_ref()
            .is_some_and(|previous| previous.id == request.id)
    }) {
        if entry
            .approval
            .as_ref()
            .is_some_and(|previous| previous.revision > request.revision)
        {
            return;
        }
        entry.approval = Some(request.clone());
    } else {
        entries.push(Entry {
            id: format!("approval:{}", request.id),
            kind: Some(super::entries::EntryKind::System),
            approval: Some(request.clone()),
            ..Entry::default()
        });
    }
}

/// Keep live projections on same-session reload, never across a session switch.
/// History contains messages, not approval events: this is not persistent replay.
pub(super) fn retain(entries: &mut Vec<Entry>, previous: &[Entry]) {
    // Match non-approval neighbors in transcript order. Live text rows have
    // temporary IDs; their content is a fallback until history supplies an ID.
    // Operation identity survives tool completion, retries and output changes.
    let mut cursor = 0;
    let anchors: Vec<_> = previous
        .iter()
        .map(|entry| {
            if entry.approval.is_some() {
                return None;
            }
            let remaining = &entries[cursor..];
            let matched = remaining
                .iter()
                .position(|candidate| {
                    candidate.kind == entry.kind
                        && ((entry.operation_id.is_some()
                            && candidate.operation_id == entry.operation_id)
                            || (!entry.id.is_empty()
                                && candidate.id == entry.id
                                && candidate.raw == entry.raw))
                })
                .or_else(|| {
                    remaining.iter().position(|candidate| {
                        candidate.kind == entry.kind
                            && candidate.approval.is_none()
                            && !entry.raw.is_empty()
                            && candidate.raw == entry.raw
                    })
                })?;
            cursor += matched + 1;
            Some(cursor - 1)
        })
        .collect();
    let mut retained = Vec::new();
    let mut predecessor = None;
    for (index, entry) in previous.iter().enumerate() {
        if let Some(anchor) = anchors[index] {
            predecessor = Some(anchor);
        }
        if entry.approval.is_some() {
            let position = predecessor.map(|anchor| anchor + 1).unwrap_or_else(|| {
                anchors[index + 1..]
                    .iter()
                    .flatten()
                    .next()
                    .copied()
                    .unwrap_or(entries.len())
            });
            retained.push((position, entry.clone()));
        }
    }
    // Offsets account for earlier notices sharing the same neighboring row.
    for (offset, (position, entry)) in retained.into_iter().enumerate() {
        entries.insert(position + offset, entry);
    }
}

const APPROVAL_ACCENT: Color = Color::Yellow;

pub(super) fn lines(request: &Request, width: usize) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let state = match request.state {
        State::Pending if !request.is_human_pending() => {
            let status = Line::from(Span::styled(
                "Approval reviewing",
                Style::default().fg(APPROVAL_ACCENT),
            ));
            return gutter::block(&[status], gutter::SYSTEM_MARK, Style::default(), width);
        }
        State::Pending => "pending",
        State::Approved => "approved",
        State::Rejected => "rejected",
        State::Withdrawn => "withdrawn",
        State::Expired => "expired",
        State::Superseded => "superseded",
    };
    if request.state != State::Pending {
        // A decision is not evidence that the underlying operation executed.
        let operation = if request.title.trim().is_empty() {
            request.subject.source.as_str()
        } else {
            request.title.as_str()
        };
        rows.push(Line::from(vec![
            Span::styled("Approval ", Style::default().fg(APPROVAL_ACCENT)),
            Span::raw(escape_plain_text(state)),
            Span::raw(" · "),
            Span::raw(escape_plain_text(operation)),
            Span::raw(" · "),
            Span::raw(application_label(request.application)),
        ]));
        return gutter::block(&rows, gutter::SYSTEM_MARK, Style::default(), width);
    }
    rows.push(Line::from(Span::styled(
        format!("Approval {state}"),
        Style::default()
            .fg(APPROVAL_ACCENT)
            .add_modifier(Modifier::BOLD),
    )));
    field(&mut rows, "Approval", &request.title);
    field(&mut rows, "ID", &request.id);
    field(&mut rows, "Operation", &request.subject.source);
    field(&mut rows, "Reason", &request.reason);
    choices(&mut rows, request);
    field(
        &mut rows,
        "Authorization",
        if request.kind == otto_core::approval::Kind::Confirmation {
            "proposal confirmation"
        } else if request.persistent {
            "persistent"
        } else {
            "once"
        },
    );
    field(
        &mut rows,
        "Application",
        application_label(request.application),
    );
    if !request.subject.details.is_empty() {
        rows.push(Line::from("Request details:"));
        // Tool approval specs serialize JSON objects/arrays into Subject.details.
        // Decode at that boundary only. Plain strings (including shell/regex
        // backslashes and JSON string literals) must never be unescaped heuristically.
        match serde_json::from_str::<Value>(&request.subject.details) {
            Ok(value @ (Value::Object(_) | Value::Array(_))) => detail(&mut rows, &value, 1),
            _ => literal(&mut rows, &request.subject.details, 1),
        }
    }
    if request.is_human_pending() {
        rows.push(Line::from(Span::styled(
            "Review in approval panel · panel: Approve [y] / Deny [n]",
            Style::default().fg(APPROVAL_ACCENT),
        )));
    }
    gutter::block(&rows, gutter::SYSTEM_MARK, Style::default(), width)
}

fn application_label(state: ApplicationState) -> &'static str {
    match state {
        ApplicationState::NotRequired => "not required",
        ApplicationState::NotStarted => "not started",
        ApplicationState::Applying => "applying",
        ApplicationState::Applied => "applied",
        ApplicationState::Failed => "failed",
        ApplicationState::Unknown => "unknown",
    }
}

/// Unabridged review record, available in the approval panel even after a
/// resolved transcript entry contracts to a single status line.
pub(super) fn full_record(request: &Request) -> String {
    let mut rows = Vec::new();
    if let Some(assessment) = request
        .review
        .as_ref()
        .and_then(|review| review.assessment.as_ref())
    {
        field(&mut rows, "Review reason", &assessment.reason);
    }
    field(&mut rows, "Approval", &request.title);
    field(&mut rows, "ID", &request.id);
    field(
        &mut rows,
        "State",
        match request.state {
            State::Pending if !request.is_human_pending() => "reviewing",
            State::Pending => "pending",
            State::Approved => "approved",
            State::Rejected => "rejected",
            State::Withdrawn => "withdrawn",
            State::Expired => "expired",
            State::Superseded => "superseded",
        },
    );
    field(&mut rows, "Operation", &request.subject.source);
    field(&mut rows, "Reason", &request.reason);
    choices(&mut rows, request);
    field(
        &mut rows,
        "Authorization",
        if request.kind == otto_core::approval::Kind::Confirmation {
            "proposal confirmation"
        } else if request.persistent {
            "persistent"
        } else {
            "once"
        },
    );
    field(
        &mut rows,
        "Application",
        application_label(request.application),
    );
    field(
        &mut rows,
        "Decision source",
        request.decision.as_ref().map_or("", |d| &d.transport),
    );
    field(
        &mut rows,
        "Feedback",
        request.decision.as_ref().map_or("", |d| &d.feedback),
    );
    field(&mut rows, "Application error", &request.application_error);
    if !request.subject.details.is_empty() {
        rows.push(Line::from("Request details:"));
        match serde_json::from_str::<Value>(&request.subject.details) {
            Ok(value @ (Value::Object(_) | Value::Array(_))) => detail(&mut rows, &value, 1),
            _ => literal(&mut rows, &request.subject.details, 1),
        }
    }
    rows.iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn choices(rows: &mut Vec<Line<'static>>, request: &Request) {
    for choice in &request.options {
        field(rows, &format!("Decision — {}", choice.label), &choice.scope);
    }
}

fn field(rows: &mut Vec<Line<'static>>, label: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    rows.push(Line::from(format!("{label}:")));
    literal(rows, value, 1);
}

fn detail(rows: &mut Vec<Line<'static>>, value: &Value, depth: usize) {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (key, value) in fields {
                if value.as_str() == Some("") || value.is_null() {
                    continue;
                }
                literal(rows, &format!("{key}:"), depth);
                detail(rows, value, depth + 1);
            }
        }
        Value::Array(values) if !values.is_empty() => {
            for (index, value) in values.iter().enumerate() {
                literal(rows, &format!("[{index}]:"), depth);
                detail(rows, value, depth + 1);
            }
        }
        Value::String(text) => literal(rows, text, depth),
        _ => literal(rows, &value.to_string(), depth),
    }
}

fn literal(rows: &mut Vec<Line<'static>>, text: &str, depth: usize) {
    // Normalize real layout controls, not the two characters backslash+n/t/r.
    // Expand tabs ourselves: terminal spans must not rely on terminal tab stops.
    let text = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let safe = escape_plain_text(&text);
    let indent = "  ".repeat(depth.min(12));
    rows.extend(
        safe.split('\n')
            .map(|line| Line::from(format!("{indent}{line}"))),
    );
}

#[cfg(test)]
mod record_tests;
