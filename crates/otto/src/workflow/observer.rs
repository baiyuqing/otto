//! Read-only projections of persisted workflow state for workspace observers.
//!
//! No store is initialized: absent databases return defaults, while invalid,
//! inaccessible or incompatible databases return errors. Status strings and
//! step kinds are copied from storage, never inferred from steps or attempts.
//! Durations are whole seconds computed at read time from stored timestamps.
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Newest-first run headers of one workspace plus workspace-wide counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunList {
    pub runs: Vec<RunSummary>,
    /// Number of persisted runs with status `running` in the whole workspace.
    pub running: usize,
    /// Number of persisted runs with status `waiting` in the whole workspace.
    pub waiting: usize,
    /// True when the workspace has more runs than `runs` holds.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: String,
    pub workflow: String,
    pub status: String,
    /// RFC 3339 timestamp as stored.
    pub created_at: String,
    /// For `succeeded`, `failed` and `canceled`: `updated_at - created_at`.
    /// For any other status: now minus `created_at`. Never negative.
    pub elapsed_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDetail {
    pub summary: RunSummary,
    pub model: String,
    pub forked_from_run_id: Option<String>,
    /// The first 512 characters of the run input.
    pub input: String,
    /// True when the stored input is longer than 512 characters.
    pub input_truncated: bool,
    pub steps: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    /// The stored step kind (`agent`, `approval` or `handoff`).
    pub kind: String,
    pub needs: Vec<String>,
    pub agent: String,
    pub status: String,
    pub attempt: u32,
    pub error: String,
    /// Start of the current attempt, or creation of the approval request.
    pub started_at: Option<String>,
    /// End of the current attempt, or the response to the approval request.
    pub finished_at: Option<String>,
    /// `finished_at - started_at` when both exist; now minus `started_at` when
    /// only the start exists and the step status is `running` or `waiting`;
    /// otherwise `None`. Never negative.
    pub elapsed_secs: Option<u64>,
    /// True when the step result was reused from another run.
    pub reused: bool,
}

/// Return the newest run headers of `workspace` (at most `limit`; the caller
/// guarantees `limit <= 100`), the counts of `running` and `waiting` runs over
/// the whole workspace, and whether older runs exist beyond `limit`. A `limit`
/// of 0 returns no headers and the real counts. Text fields are bounded to 256
/// characters; an oversized or unparsable stored value fails the read rather
/// than being truncated.
pub fn runs(db: &Path, workspace: &str, limit: usize) -> Result<RunList, String> {
    super::observer_projection::runs(db, workspace, limit)
}

/// Return one run of `workspace` with its step graph, or `Ok(None)` when the
/// run is absent or owned by another workspace. Detail is limited to 256 steps,
/// with 2,048 characters of diagnostic text per step and 512 characters of run
/// input. Oversized structural fields fail rather than silently changing
/// identities or dependency edges.
pub fn run(db: &Path, workspace: &str, id: &str) -> Result<Option<RunDetail>, String> {
    super::observer_projection::run(db, workspace, id)
}

/// One step's on-demand detail. Text excerpts are the first 2,048 characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepDetail {
    pub run: String,
    pub step: String,
    /// The stored step kind (`agent`, `approval` or `handoff`).
    pub kind: String,
    /// The stored step status.
    pub status: String,
    /// The stored current attempt number; 0 before the first attempt.
    pub attempt: u32,
    pub prompt: String,
    pub prompt_truncated: bool,
    pub result: String,
    pub result_truncated: bool,
    /// Set when the step result was reused from another run.
    pub source: Option<StepSource>,
    /// Ascending by attempt number; the newest 64 when there are more.
    pub attempts: Vec<AttemptSummary>,
    pub attempts_truncated: bool,
    /// The step's approval request, if it has one.
    pub approval: Option<ApprovalRequest>,
    /// This step's events, ascending by `seq`; the newest 64 when there are more.
    pub events: Vec<Event>,
    pub events_truncated: bool,
}

/// The run, step and attempt a step's result was reused from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepSource {
    pub run_id: String,
    pub step_id: String,
    pub attempt: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptSummary {
    pub attempt: u32,
    /// The stored attempt status.
    pub status: String,
    /// RFC 3339 timestamp as stored.
    pub started_at: String,
    pub finished_at: Option<String>,
    /// `finished_at - started_at` when both exist; now minus `started_at`
    /// only while the attempt status is `running`; otherwise `None`. Never
    /// negative.
    pub elapsed_secs: Option<u64>,
    /// The first 2,048 characters of the stored error.
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    /// `pending`, `approved`, `rejected` or `canceled`.
    pub status: String,
    /// The first 2,048 characters of the request prompt.
    pub prompt: String,
    pub prompt_truncated: bool,
    pub created_at: String,
    pub responded_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    /// RFC 3339 timestamp as stored.
    pub occurred_at: String,
    /// The stored event kind, for example `step_started` or `run_failed`.
    pub kind: String,
    /// Empty for run-level events.
    pub step_id: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventPage {
    /// Ascending by `seq`; every `seq` is greater than the requested `after`.
    pub events: Vec<Event>,
    /// The last returned `seq`, or the requested `after` when `events` is empty.
    pub next_after: i64,
    /// True when more events exist after `next_after`.
    pub more: bool,
}

/// Return one step of a run of `workspace` with its prompt, result, attempts,
/// approval request and events, or `Ok(None)` when the run is absent, owned by
/// another workspace, or has no such step. Text is limited to 2,048 characters
/// per field, attempts and step events to the newest 64 each. Oversized
/// identifiers fail the read.
pub fn step(
    db: &Path,
    workspace: &str,
    run: &str,
    step: &str,
) -> Result<Option<StepDetail>, String> {
    super::observer_step_projection::step(db, workspace, run, step)
}

/// Return events of a run of `workspace` with `seq > after`, at most `limit`
/// (the caller guarantees `1..=200`), or `Ok(None)` when the run is absent or
/// owned by another workspace.
pub fn events(
    db: &Path,
    workspace: &str,
    run: &str,
    after: i64,
    limit: usize,
) -> Result<Option<EventPage>, String> {
    super::observer_step_projection::events(db, workspace, run, after, limit)
}

/// Directory name of the per-attempt session files, under `<home>/.otto`.
/// The attempt writer and the transcript reader use this one constant.
pub(crate) const SESSIONS_DIR: &str = "workflow-sessions";

/// Whether an attempt transcript could be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptState {
    Available,
    /// The file is absent, unreadable, over 16 MiB, failed a path check, or
    /// could not be decoded.
    Missing,
}

/// The F6 projection of one attempt's session file: assistant text, tool
/// calls and tool results. No reasoning and no prompts. Never carries a path.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepTranscript {
    pub run: String,
    pub step: String,
    pub attempt: u32,
    pub state: TranscriptState,
    /// Empty when `state` is `missing`.
    pub entries: Vec<crate::subagent::tasks::observed::ObserverEntry>,
    /// True when the projection dropped earlier output or cut fields.
    pub truncated: bool,
}

/// Return the transcript of one attempt of a step of `workspace`. `attempt`
/// `None` selects the step's current attempt. `Ok(None)` when the run is
/// absent or foreign, the step is absent or an approval step, or the attempt
/// is 0 or has no row. A missing or unsafe file is `Missing`, not an error.
pub fn transcript(
    db: &Path,
    workspace: &str,
    run: &str,
    step: &str,
    attempt: Option<u32>,
) -> Result<Option<StepTranscript>, String> {
    transcript_with(db, workspace, run, step, attempt, None)
}

/// [`transcript`], also reading an encrypted `.jsonl.ottoenc` step transcript
/// through `sessions`, the process's session repository. Without one, or with
/// a repository that cannot decrypt it, such a file is `Missing`.
pub fn transcript_with(
    db: &Path,
    workspace: &str,
    run: &str,
    step: &str,
    attempt: Option<u32>,
    sessions: Option<&dyn otto_session::SessionRepository>,
) -> Result<Option<StepTranscript>, String> {
    super::observer_transcript_projection::transcript(db, workspace, run, step, attempt, sessions)
}
