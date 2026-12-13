//! The writer thread of one logged turn.
//!
//! The thread is started by [`super::Turn::start_running`] and owns the
//! turn's [`SegmentWriter`]. It
//!
//! 1. waits until the session file exists, opens the session's event log
//!    (which recovers an unended newest segment) and begins the turn's
//!    segment, retrying while the previous turn's writer still holds the log.
//!    After a segment began, a retention error the log kept (an expired
//!    segment that could not be deleted) is logged as
//!    `event_log_retention_failed`; it does not fail the turn's log;
//! 2. repeatedly takes every queued record, waiting until `sync_interval`
//!    has passed since the previous `append` started (not once the `turn_end`
//!    record is queued), appends the batch (one `sync_all`) and wakes the
//!    readers after `append` returned.
//!
//! It exits when the `turn_end` record is durable, when the phase leaves
//! `Logging` (a failure, the turn was dropped before its `turn_end` record, or
//! the fall back to memory)
//! and when an error ends the phase itself. It holds the [`EventHub`] and
//! never the turn, and it is not joined: dropping its handle detaches it.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use otto_core::wire::events::TURN_END;
use otto_platform::log::Logger;
use otto_session::event_log::{EventLogError, SegmentWriter};

use super::event_store::{BeginState, EventHub};
use crate::session_event_log::SessionEventLog;

/// How often the thread looks for the session file, or for the previous
/// turn's writer to finish, while it has no segment.
const BEGIN_POLL: Duration = Duration::from_millis(10);

pub(super) struct WriterContext {
    pub(super) source: Arc<SessionEventLog>,
    pub(super) turn_id: String,
    pub(super) log: Arc<Logger>,
    /// The turn's log identifiers, the fields of every line the thread logs.
    pub(super) ids: Vec<(&'static str, String)>,
}

/// Starts the writer thread for `hub`. An error is the operating system
/// refusing to start the thread.
pub(super) fn spawn(hub: Arc<EventHub>, context: WriterContext) -> io::Result<()> {
    let name = format!("otto-events-{}", context.turn_id.get(..8).unwrap_or("turn"));
    std::thread::Builder::new()
        .name(name)
        .spawn(move || run(&hub, &context))
        .map(drop)
}

fn run(hub: &EventHub, context: &WriterContext) {
    let mut writer = match begin(hub, context) {
        Begun::Ready(writer) => writer,
        Begun::Stopped => return,
        Begun::Failed(error) => {
            hub.fail(&error);
            return;
        }
    };
    let interval = context.source.sync_interval();
    let mut last_started: Option<Instant> = None;
    while let Some(batch) = hub.next_batch(interval, last_started) {
        last_started = Some(Instant::now());
        let ended = batch
            .last()
            .is_some_and(|event| event.event_type == TURN_END);
        let records: Vec<Vec<u8>> = batch
            .into_iter()
            .map(|event| event.json.into_bytes())
            .collect();
        context.source.note_append();
        if let Err(error) = writer.append(&records) {
            hub.fail(&error.to_string());
            return;
        }
        // The records are durable: wake the readers of the session stream.
        context.source.notify_appended();
        if !hub.after_append(ended) {
            return;
        }
    }
}

enum Begun {
    Ready(SegmentWriter),
    /// The phase left `Logging`, or the turn fell back to memory.
    Stopped,
    Failed(String),
}

fn begin(hub: &EventHub, context: &WriterContext) -> Begun {
    loop {
        // The turn's end is read before the file is looked for: once the
        // `turn_end` record is queued the turn performs no more session
        // writes, so a missing file is then final.
        let sealed = match hub.begin_state() {
            BeginState::Stop => return Begun::Stopped,
            BeginState::Waiting => false,
            BeginState::Sealed => true,
        };
        match context.source.open() {
            Err(error) => return Begun::Failed(error.to_string()),
            Ok(Some(log)) => match log.begin_segment(&context.turn_id) {
                Ok(writer) => {
                    if let Some(error) = log.take_retention_error() {
                        let mut fields = context.ids.clone();
                        fields.push(("error", error));
                        context.log.warn("event_log_retention_failed", &fields);
                    }
                    return if hub.resolve(log) {
                        Begun::Ready(writer)
                    } else {
                        Begun::Stopped
                    };
                }
                // The previous turn's writer has not made its `turn_end`
                // record durable yet.
                Err(EventLogError::WriterActive) => {}
                Err(error) => return Begun::Failed(error.to_string()),
            },
            Ok(None) if sealed => {
                hub.fall_back_to_memory();
                return Begun::Stopped;
            }
            Ok(None) => {}
        }
        hub.pause(BEGIN_POLL);
    }
}
