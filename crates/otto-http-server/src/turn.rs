//! One turn of a session: its summary state and its event stream.
//!
//! The agent calls [`Turn::emitter`]'s closure synchronously. The closure
//! serializes the event and hands it to the turn's event store
//! ([`event_store`]) under a short lock; it performs no file I/O and never
//! waits, so a slow SSE reader or a slow disk never applies backpressure to
//! the provider loop.
//!
//! Where the events live depends on the session. A session with a file
//! writes them to the turn's segment of the session's event log, from a
//! writer thread owned by the turn ([`event_writer`]), and readers are served
//! only records the log returns. A session without a file, a turn that ends
//! while queued and a turn that finishes before its session file exists keep
//! their events in memory. A turn whose log stops being written keeps running
//! and its readers end after the records that are durable. The phases and
//! their transitions are in [`event_store`].
//!
//! A reader calls [`Turn::read_events`] with the sequence number it wants next
//! and waits on [`Turn::subscribe`]'s version for more. A reader subscribes
//! before it reads, and every change a reader can observe bumps the version
//! after the change, so a change that lands after a read still wakes the
//! reader. Earlier turns of a session are read from the event log with
//! [`LoggedTurn`] while their segment is retained.

mod event_read;
mod event_store;
mod event_writer;
mod lifecycle;

pub use event_read::{EventFrame, EventPage, LoggedTurn, StreamState};
pub use event_store::SegmentOutlook;
pub use lifecycle::TurnOutcome;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use otto_core::agent::events::Event;
use otto_core::model::Usage;
use otto_core::wire::events::{WireEvent, to_wire};
use serde::Serialize;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use otto_platform::log::Logger;

use otto_runtime::metrics::{Metrics, ProviderOperationMetric};

use crate::session_event_log::SessionEventLog;
use event_store::{EventHub, FailureReport, ReadPlan, StoredEvent};
use event_writer::WriterContext;
use lifecycle::Phase;

/// Accepted with `"queue": true` behind another turn; not started yet.
pub const TURN_QUEUED: &str = "queued";
pub const TURN_RUNNING: &str = "running";
pub const TURN_OK: &str = "ok";
pub const TURN_ERROR: &str = "error";
pub const TURN_CANCELED: &str = "canceled";

/// Why a turn started.
pub const TRIGGER_USER: &str = "user";
pub const TRIGGER_TASK: &str = "task";
/// A wake turn that resumes a turn process loss interrupted.
pub const TRIGGER_RECOVERY: &str = "recovery";

#[derive(Debug)]
struct TurnState {
    phase: Phase,
    text: String,
    completed_text_bytes: usize,
    /// `None` until a usage event with `present` arrives.
    usage: Option<Usage>,
    tool_start: Option<Instant>,
    provider_requests: u64,
    provider_time: Duration,
    tool_calls: u64,
    tool_time: Duration,
}

impl TurnState {
    /// Adds `usage` to the turn's total.
    fn add_usage(&mut self, usage: Usage) {
        self.usage = Some(match self.usage {
            Some(total) => total.saturating_add(usage),
            None => usage,
        });
    }
}

/// A turn and its event stream.
#[derive(Debug)]
pub struct Turn {
    pub id: String,
    /// Set once, before the turn is published; read-only afterwards.
    pub trigger: &'static str,
    /// The session and the caller's request ID (empty when none), set before
    /// the turn is published; they go on every log event of the turn.
    session_id: String,
    request_id: String,
    log: Arc<Logger>,
    cancel: CancellationToken,
    state: Mutex<TurnState>,
    /// The turn's events, shared with its writer thread.
    hub: Arc<EventHub>,
    /// The session's event log. `None` keeps the events in memory.
    events: Option<Arc<SessionEventLog>>,
}

impl Turn {
    /// A turn that has not started: it waits in its session's queue, or it
    /// was created and [`Turn::start_running`] has not been called.
    /// [`Turn::start_running`] moves it to running; [`Turn::finish`] ends it
    /// without it ever running.
    pub fn new(id: String, trigger: &'static str, cancel: CancellationToken) -> Self {
        Self {
            id,
            trigger,
            session_id: String::new(),
            request_id: String::new(),
            log: Arc::new(Logger::discard()),
            cancel,
            state: Mutex::new(TurnState {
                phase: Phase::queued(),
                text: String::new(),
                completed_text_bytes: 0,
                usage: None,
                tool_start: None,
                provider_requests: 0,
                provider_time: Duration::ZERO,
                tool_calls: 0,
                tool_time: Duration::ZERO,
            }),
            hub: Arc::new(EventHub::new()),
            events: None,
        }
    }

    /// Names the session, the caller's request ID, and the log the turn's
    /// events are written to. Call before the turn is shared.
    pub fn with_log(mut self, log: Arc<Logger>, session_id: &str, request_id: &str) -> Self {
        self.log = log;
        self.session_id = session_id.to_string();
        self.request_id = request_id.to_string();
        self
    }

    /// Names the session's event log, where a running turn of a session with
    /// a file writes its events. Call before the turn is shared.
    pub(crate) fn with_event_log(mut self, events: Arc<SessionEventLog>) -> Self {
        self.events = Some(events);
        self
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    /// `session_id`, `turn_id` and, when the turn has one, `request_id`.
    pub fn log_ids(&self) -> Vec<(&'static str, String)> {
        let mut fields = vec![
            ("session_id", self.session_id.clone()),
            ("turn_id", self.id.clone()),
        ];
        if !self.request_id.is_empty() {
            fields.push(("request_id", self.request_id.clone()));
        }
        fields
    }

    /// The per-turn totals `turn_finished` reports.
    pub fn log_totals(&self) -> Vec<(&'static str, String)> {
        let state = self.lock();
        let usage = state.usage.unwrap_or_default();
        vec![
            ("provider_requests", state.provider_requests.to_string()),
            ("provider_ms", state.provider_time.as_millis().to_string()),
            ("tool_calls", state.tool_calls.to_string()),
            ("tool_ms", state.tool_time.as_millis().to_string()),
            ("input_tokens", usage.input_tokens.to_string()),
            ("output_tokens", usage.output_tokens.to_string()),
        ]
    }

    /// Moves a queued turn to running before it appends anything to the
    /// session's `history_len` messages. The duration and `started_at` count
    /// from here. A turn of a session with a file starts its writer thread,
    /// which creates the turn's segment once the session file exists. A turn
    /// that is running or finished is left as it is.
    pub fn start_running(&self, history_len: usize) {
        if self.lock().phase.start(history_len) {
            self.begin_event_log();
        }
    }

    /// Moves the event store from memory to the log and starts the writer
    /// thread, for a session that persists. A failure to start the thread is
    /// a log failure: the turn continues without a log.
    fn begin_event_log(&self) {
        let Some(source) = &self.events else {
            return;
        };
        if !source.persists() {
            return;
        }
        let report = Arc::new(FailureReport {
            log: Arc::clone(&self.log),
            ids: self.log_ids(),
            metrics: Arc::clone(source.metrics()),
        });
        if !self
            .hub
            .start_logging(report, source.pending_limit(), source.ticket())
        {
            return;
        }
        let context = WriterContext {
            source: Arc::clone(source),
            turn_id: self.id.clone(),
            log: Arc::clone(&self.log),
            ids: self.log_ids(),
        };
        if let Err(error) = event_writer::spawn(Arc::clone(&self.hub), context) {
            self.hub
                .fail(&format!("the writer thread did not start: {error}"));
        }
    }

    /// How many history messages predate this turn; `None` while queued and
    /// for a turn that ended while queued.
    pub fn history_start(&self) -> Option<usize> {
        self.lock().phase.history_start()
    }

    /// Hands `event` to the event store. It performs no file I/O and does not
    /// wait for the writer thread.
    pub fn push_event(&self, event: WireEvent) {
        self.store_event(event);
    }

    /// Serializes `event` once, outside every lock, and stores it. A record
    /// holds no newline: serialized strings escape it, so a newline can only
    /// be whitespace inside a raw JSON value such as `tool_args`, which
    /// removing keeps the value equal.
    fn store_event(&self, event: WireEvent) {
        let event_type = event.event_type.clone();
        let mut json = serde_json::to_string(&event).unwrap_or_else(|_| {
            format!(
                r#"{{"type":{}}}"#,
                serde_json::Value::String(event_type.clone())
            )
        });
        if json.contains('\n') {
            json.retain(|character| character != '\n');
        }
        self.hub.push(StoredEvent { event_type, json });
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TurnState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Whether the turn is finished: [`Turn::finish`] has been called.
    pub fn is_done(&self) -> bool {
        self.lock().phase.is_finished()
    }

    /// Whether the turn has started and has not finished.
    pub fn is_running(&self) -> bool {
        self.lock().phase.is_running()
    }

    /// Whether the turn can still get a segment in the session's event log:
    /// `Pending` while no event is stored and logging has not started, or the
    /// writer has not created the segment; `None` otherwise, including a turn
    /// that ended while queued and holds its events in memory.
    /// The version of [`Turn::subscribe`] is bumped when the answer changes
    /// from `Pending` to `None` without a segment, and after the writer's
    /// first append.
    pub fn segment_outlook(&self) -> SegmentOutlook {
        self.hub.segment_outlook()
    }

    /// A version receiver. Create it before the first [`Turn::read_events`]:
    /// every change a reader can observe bumps the version after the change,
    /// so a change that lands after a read still wakes the reader.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.hub.subscribe()
    }

    /// The events from sequence number `after` onward that readers may see,
    /// and whether the stream ends after them.
    ///
    /// In memory that is every stored event. In the log it is the records the
    /// log returns, at most 1 MiB per call; a record that is not durable yet
    /// is not returned. The stream ends after the `turn_end` event was
    /// delivered, or, when the log stopped being written, after the last
    /// durable record. A read that fails ends the stream and is logged.
    pub async fn read_events(&self, after: u64) -> EventPage {
        let page = match self.hub.plan_read(after) {
            ReadPlan::Page(page) => page,
            ReadPlan::Log { log, rule } => event_read::read_log(log, &self.id, after, rule).await,
        };
        if let StreamState::Failed(error) = &page.state {
            event_read::report_read_failure(&self.log, self.log_ids(), error.clone());
        }
        page
    }

    /// Moves a queued or running turn to finished with `outcome` and stores
    /// the `turn_end` event. The turn is done when this returns; the
    /// `turn_end` event can still be waiting for the writer thread. Returns
    /// the turn's duration, counted from its start, or from its queue time
    /// when it never ran. A finished turn is left as it is: no second
    /// `turn_end` event is stored, and the duration of the first call is
    /// returned.
    pub fn finish(&self, outcome: TurnOutcome) -> Duration {
        let (end, elapsed) = {
            let mut state = self.lock();
            let changed = state.phase.finish(outcome);
            let elapsed = state.phase.elapsed().unwrap_or_default();
            if !changed {
                return elapsed;
            }
            (
                WireEvent::turn_end(state.phase.status(), state.phase.error_text()),
                elapsed,
            )
        };
        self.store_event(end);
        // Wakes `wait_done` whichever phase the event store is in.
        self.hub.bump();
        elapsed
    }

    pub fn summary(&self) -> TurnSummary {
        let state = self.lock();
        TurnSummary {
            id: self.id.clone(),
            trigger: self.trigger.to_string(),
            status: state.phase.status().to_string(),
            error: state.phase.error_text().to_string(),
            text: state.text.clone(),
            usage: state.usage.unwrap_or_default(),
            usage_present: state.usage.is_some(),
            started_at: state.phase.started_at(),
            finished_at: state.phase.finished_at(),
        }
    }

    /// The callback `Controller::prompt` and `WakeOperation::run` are given.
    /// It converts each event to wire form, accumulates text and usage,
    /// records metrics, and hands the event to the event store.
    pub fn emitter<'a>(
        self: &'a std::sync::Arc<Self>,
        metrics: &'a std::sync::Arc<Metrics>,
    ) -> impl FnMut(Event) + Send + use<'a> {
        move |event: Event| {
            let mut wire = to_wire(&event);
            {
                let mut state = self.lock();
                if matches!(event, Event::ProviderUsage { .. }) {
                    state.completed_text_bytes = state.text.len();
                }
                match &event {
                    Event::AgentStarted => wire.turn_id = self.id.clone(),
                    Event::TextDelta { text } => state.text.push_str(text),
                    Event::ProviderRetry {
                        interrupted_output: true,
                        ..
                    } => {
                        let keep = state.completed_text_bytes;
                        state.text.truncate(keep);
                    }
                    Event::ProviderUsage { usage, present, .. } if *present => {
                        state.add_usage(*usage);
                    }
                    Event::Notification { usage, present, .. } if *present => {
                        state.add_usage(*usage);
                    }
                    Event::ProviderApiCall {
                        operation_id,
                        kind: _,
                        provider,
                        model,
                        duration,
                        attempts,
                        status,
                        outcome,
                    } => {
                        // The metric is recorded and the call returns: the API
                        // call is not part of the event stream.
                        state.provider_requests += 1;
                        state.provider_time += *duration;
                        drop(state);
                        let mut fields = self.log_ids();
                        fields.extend([
                            ("provider", provider.to_string()),
                            ("model", model.to_string()),
                            ("status", status.name().to_string()),
                            ("attempts", attempts.to_string()),
                            ("duration_ms", duration.as_millis().to_string()),
                        ]);
                        self.log.info("provider_request_finished", &fields);
                        metrics.provider_api_request(ProviderOperationMetric {
                            provider,
                            model,
                            status: status.name(),
                            elapsed: *duration,
                            operation_id,
                            attempts: *attempts,
                            outcome,
                        });
                        return;
                    }
                    Event::ToolCallStarted { tool_name, .. } => {
                        state.tool_start = Some(Instant::now());
                        metrics.operation_attempt(tool_name);
                    }
                    Event::ToolCallFinished {
                        tool_name,
                        result,
                        outcome,
                        ..
                    } => {
                        let elapsed = state
                            .tool_start
                            .map(|start| start.elapsed())
                            .unwrap_or_default();
                        let is_error = result.is_error;
                        let tool_name = tool_name.clone();
                        state.tool_calls += 1;
                        state.tool_time += elapsed;
                        drop(state);
                        let mut fields = self.log_ids();
                        fields.extend([
                            ("tool", tool_name.clone()),
                            ("status", if is_error { "error" } else { "ok" }.to_string()),
                            ("duration_ms", elapsed.as_millis().to_string()),
                        ]);
                        self.log.info("tool_call_finished", &fields);
                        metrics.tool_call(&tool_name, is_error, elapsed);
                        if outcome.effect_certainty == otto_core::model::EffectCertainty::Unknown {
                            metrics.operation_unknown_effect(
                                &tool_name,
                                disposition_name(outcome.disposition),
                            );
                        }
                        self.store_event(wire);
                        return;
                    }
                    _ => {}
                }
            }
            self.store_event(wire);

            if let Event::ProviderUsage { usage, present, .. } = &event
                && *present
            {
                metrics.tokens(usage);
            }
        }
    }
}

fn disposition_name(disposition: otto_core::model::OperationDisposition) -> &'static str {
    match disposition {
        otto_core::model::OperationDisposition::Succeeded => "succeeded",
        otto_core::model::OperationDisposition::Error => "error",
        otto_core::model::OperationDisposition::Cancelled => "cancelled",
        otto_core::model::OperationDisposition::DeadlineExceeded => "deadline_exceeded",
        otto_core::model::OperationDisposition::Interrupted => "interrupted",
    }
}

/// Field order matches, so the JSON bytes match.
#[derive(Debug, Clone, Serialize)]
pub struct TurnSummary {
    pub id: String,
    pub trigger: String,
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    pub text: String,
    pub usage: Usage,
    pub usage_present: bool,
    pub started_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
}

impl Drop for Turn {
    /// A turn dropped before its `turn_end` event ends its writer thread. One
    /// dropped after it leaves the thread to append the queued records.
    fn drop(&mut self) {
        self.hub.abandon();
    }
}

/// True for a turn id: 32 lowercase hexadecimal characters, which is what
/// `new_id` produces and what a segment file name carries.
pub fn is_turn_id(candidate: &str) -> bool {
    candidate.len() == 32
        && candidate
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests;
