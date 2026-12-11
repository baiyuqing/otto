//! Where the events of one turn are kept.
//!
//! [`EventStore`] is the phase of the turn's events. The phase changes only
//! through the functions of [`EventHub`], each under the hub's lock:
//!
//! ```text
//! Empty --push--------> Memory
//! Empty --start_logging--> Logging --after_append(turn_end)--> Logged
//! Logging --fall_back_to_memory--> Memory
//! Logging --fail / abandon / overflow--> Failed
//! ```
//!
//! - `Empty`: no event is stored and logging has not started. A queued turn,
//!   or a running turn before [`EventHub::start_logging`]. The first
//!   [`EventHub::push`] moves it to `Memory`; `start_logging` moves it to
//!   `Logging`.
//! - `Memory`: at least one event is held in memory and served from memory.
//!   Used for a session without a file, for a turn that ends while queued and
//!   for a turn that finishes before its session file exists. It takes events
//!   while its [`Intake`] is `Open` and seals on `turn_end`.
//! - `Logging`: emitted events wait in a pending queue of serialized records.
//!   The writer thread of the turn ([`super::event_writer`]) takes all pending
//!   records, appends them to the turn's segment and wakes the readers after
//!   the append returned. Readers are served only records the log returns.
//! - `Failed`: a write failed, the pending queue exceeded its limit, the
//!   segment could not be created, or the turn was dropped before its
//!   `turn_end` event. The pending queue is dropped and nothing more is
//!   written. Readers receive the records
//!   that are already durable and then end.
//! - `Logged`: the `turn_end` record is durable and the writer thread has
//!   exited.
//!
//! A turn dropped after its `turn_end` event was queued (`Intake::Sealed`) does
//! not change the phase: the writer thread holds the hub and appends the
//! queued records. The `Logging` phase owns a [`Ticket`] of the session's
//! [`LoggingCount`](crate::session_event_log::LoggingCount), which drops when
//! the phase ends.
//!
//! The emit path ([`EventHub::push`]) takes the hub's lock for a push and a
//! notification. It performs no file I/O, sleeps never and does not wait for
//! the writer thread.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use otto_core::wire::events::TURN_END;
use otto_platform::log::Logger;
use otto_runtime::metrics::Metrics;
use otto_session::event_log::EventLog;
use tokio::sync::watch;

use super::event_read::{EventFrame, EventPage, ReadRule, StreamState};
use crate::session_event_log::Ticket;

/// One event, serialized once for the log and for the frames.
#[derive(Debug, Clone)]
pub(super) struct StoredEvent {
    pub(super) event_type: String,
    /// Compact JSON without a newline.
    pub(super) json: String,
}

/// Reports that a turn's events stopped being logged. It exists once per
/// logged turn and is used by whichever thread makes the phase `Failed`.
pub(super) struct FailureReport {
    pub(super) log: Arc<Logger>,
    pub(super) ids: Vec<(&'static str, String)>,
    pub(super) metrics: Arc<Metrics>,
}

impl FailureReport {
    /// Logs `event_log_failed` with the turn's identifiers and `error`, and
    /// counts the failure.
    pub(super) fn report(&self, error: &str) {
        let mut fields = self.ids.clone();
        fields.push(("error", error.to_string()));
        self.log.error("event_log_failed", &fields);
        self.metrics.event_log_failed();
    }
}

/// The turn's event log, once its segment exists.
#[derive(Clone)]
pub(super) enum LogHandle {
    /// The segment has not been created yet.
    Unresolved,
    Resolved(EventLog),
}

impl LogHandle {
    fn log(&self) -> Option<EventLog> {
        match self {
            Self::Unresolved => None,
            Self::Resolved(log) => Some(log.clone()),
        }
    }
}

/// Whether a turn that has no segment in the event log can still get one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentOutlook {
    /// The turn has not started logging, or its writer has not created the
    /// segment yet.
    Pending,
    /// The segment exists, or the turn's events are in memory only, or the
    /// log failed before a segment was created: no segment will be created.
    None,
}

/// Whether the store accepts more events.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Intake {
    Open,
    /// The `turn_end` event is stored; anything after it is dropped.
    Sealed,
}

impl Intake {
    /// The intake after `event` was stored.
    fn after(self, event: &StoredEvent) -> Self {
        if event.event_type == TURN_END {
            Self::Sealed
        } else {
            self
        }
    }
}

/// The `Logging` phase.
pub(super) struct Logging {
    pending: Vec<StoredEvent>,
    pending_bytes: usize,
    limit: usize,
    intake: Intake,
    log: LogHandle,
    report: Arc<FailureReport>,
    /// Counts the turn as logging for as long as the phase lasts.
    _ticket: Ticket,
}

pub(super) enum EventStore {
    /// No event is stored and logging has not started: a queued turn, or a
    /// running turn before `start_logging`.
    Empty,
    /// The events are held and served from memory; there is at least one.
    Memory {
        events: Vec<StoredEvent>,
        intake: Intake,
    },
    Logging(Logging),
    Failed(LogHandle),
    Logged(LogHandle),
}

/// What [`EventStore::push`] did with an event.
enum Pushed {
    Memory,
    Queued,
    /// The pending queue went over its limit and the phase is now `Failed`.
    Overflow(Arc<FailureReport>, usize),
    Ignored,
}

impl EventStore {
    fn push(&mut self, event: StoredEvent) -> Pushed {
        match self {
            Self::Empty => {
                let intake = Intake::Open.after(&event);
                *self = Self::Memory {
                    events: vec![event],
                    intake,
                };
                Pushed::Memory
            }
            Self::Memory { events, intake } => {
                if *intake == Intake::Sealed {
                    return Pushed::Ignored;
                }
                *intake = intake.after(&event);
                events.push(event);
                Pushed::Memory
            }
            Self::Logging(logging) => {
                if logging.intake == Intake::Sealed {
                    return Pushed::Ignored;
                }
                if logging.pending_bytes.saturating_add(event.json.len()) > logging.limit {
                    let report = Arc::clone(&logging.report);
                    let limit = logging.limit;
                    let log = logging.log.clone();
                    *self = Self::Failed(log);
                    return Pushed::Overflow(report, limit);
                }
                logging.intake = logging.intake.after(&event);
                logging.pending_bytes += event.json.len();
                logging.pending.push(event);
                Pushed::Queued
            }
            Self::Failed(_) | Self::Logged(_) => Pushed::Ignored,
        }
    }

    /// The phase becomes `Failed`. Returns the report when the phase was
    /// `Logging`, which is the only phase a failure can happen in.
    fn fail(&mut self) -> Option<Arc<FailureReport>> {
        let Self::Logging(logging) = self else {
            return None;
        };
        let report = Arc::clone(&logging.report);
        let log = logging.log.clone();
        *self = Self::Failed(log);
        Some(report)
    }
}

/// How a reader gets the next page.
pub(super) enum ReadPlan {
    Page(EventPage),
    Log {
        log: Option<EventLog>,
        rule: ReadRule,
    },
}

/// What the writer thread does while it waits for the session file.
pub(super) enum BeginState {
    /// The turn is running; the segment can wait for the file.
    Waiting,
    /// The turn ended and queued its `turn_end` record.
    Sealed,
    /// The phase is no longer `Logging`.
    Stop,
}

/// The state shared by a [`super::Turn`], its readers and its writer thread.
/// The writer thread holds the hub, never the turn, so dropping the turn
/// can end the thread.
pub(super) struct EventHub {
    store: Mutex<EventStore>,
    /// Wakes the writer thread: a record was queued or the phase changed.
    wake: Condvar,
    /// Bumped after every change a reader or [`super::Turn::finish`]'s
    /// waiter can observe.
    changed: watch::Sender<u64>,
}

impl std::fmt::Debug for EventHub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("EventHub").finish_non_exhaustive()
    }
}

impl EventHub {
    pub(super) fn new() -> Self {
        Self {
            store: Mutex::new(EventStore::Empty),
            wake: Condvar::new(),
            changed: watch::channel(0).0,
        }
    }

    fn lock(&self) -> MutexGuard<'_, EventStore> {
        self.store
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub(super) fn bump(&self) {
        self.changed.send_modify(|version| *version += 1);
    }

    /// `Empty` becomes `Logging`. Returns false, and changes nothing, in any
    /// other phase.
    pub(super) fn start_logging(
        &self,
        report: Arc<FailureReport>,
        limit: usize,
        ticket: Ticket,
    ) -> bool {
        let mut store = self.lock();
        if !matches!(&*store, EventStore::Empty) {
            return false;
        }
        *store = EventStore::Logging(Logging {
            pending: Vec::new(),
            pending_bytes: 0,
            limit,
            intake: Intake::Open,
            log: LogHandle::Unresolved,
            report,
            _ticket: ticket,
        });
        true
    }

    /// Stores `event`. In `Empty` and `Memory` the readers are woken; in
    /// `Logging` the writer thread is, and the readers are woken after its
    /// append.
    pub(super) fn push(&self, event: StoredEvent) {
        let pushed = self.lock().push(event);
        match pushed {
            Pushed::Memory => self.bump(),
            Pushed::Queued => {
                self.wake.notify_all();
            }
            Pushed::Overflow(report, limit) => {
                self.wake.notify_all();
                self.bump();
                report.report(&format!("the pending queue is over {limit} bytes"));
            }
            Pushed::Ignored => {}
        }
    }

    /// The next page of frames from sequence `after`, or the log to read
    /// them from.
    pub(super) fn plan_read(&self, after: u64) -> ReadPlan {
        match &*self.lock() {
            EventStore::Empty => ReadPlan::Page(EventPage::empty(StreamState::Open)),
            EventStore::Memory { events, intake } => {
                ReadPlan::Page(memory_page(events, *intake, after))
            }
            EventStore::Logging(logging) => ReadPlan::Log {
                log: logging.log.log(),
                rule: ReadRule::Live,
            },
            EventStore::Failed(handle) | EventStore::Logged(handle) => ReadPlan::Log {
                log: handle.log(),
                rule: ReadRule::Closed,
            },
        }
    }

    /// Whether the turn can still get a segment: `Empty` (a queued or just
    /// started turn) and `Logging` before the writer began the segment. A
    /// turn that ended while queued holds its `turn_end` event in `Memory`,
    /// so it has none.
    pub(super) fn segment_outlook(&self) -> SegmentOutlook {
        match &*self.lock() {
            EventStore::Empty => SegmentOutlook::Pending,
            EventStore::Logging(logging) if matches!(logging.log, LogHandle::Unresolved) => {
                SegmentOutlook::Pending
            }
            _ => SegmentOutlook::None,
        }
    }

    /// True while the phase is `Logging`: records may still be queued or
    /// not yet durable.
    #[cfg(test)]
    pub(super) fn is_logging(&self) -> bool {
        matches!(&*self.lock(), EventStore::Logging(_))
    }

    // ---- writer thread ----

    pub(super) fn begin_state(&self) -> BeginState {
        match &*self.lock() {
            EventStore::Logging(logging) => match logging.intake {
                Intake::Open => BeginState::Waiting,
                Intake::Sealed => BeginState::Sealed,
            },
            _ => BeginState::Stop,
        }
    }

    /// Records the log whose segment the writer began. False when the phase
    /// is no longer `Logging`.
    pub(super) fn resolve(&self, log: EventLog) -> bool {
        match &mut *self.lock() {
            EventStore::Logging(logging) => {
                logging.log = LogHandle::Resolved(log);
                true
            }
            _ => false,
        }
    }

    /// `Logging` becomes `Memory` with the queued events and the intake of
    /// the `Logging` phase. Called when the turn ended and its session has no
    /// file, so nothing is durable and every event, including `turn_end`, is
    /// still queued.
    pub(super) fn fall_back_to_memory(&self) {
        {
            let mut store = self.lock();
            let EventStore::Logging(logging) = &mut *store else {
                return;
            };
            let events = std::mem::take(&mut logging.pending);
            let intake = logging.intake;
            *store = EventStore::Memory { events, intake };
        }
        self.bump();
    }

    /// Waits until the writer is woken or `timeout` passed.
    pub(super) fn pause(&self, timeout: Duration) {
        let store = self.lock();
        let _ = self
            .wake
            .wait_timeout(store, timeout)
            .unwrap_or_else(|poison| poison.into_inner());
    }

    /// Takes every queued record once at least one is queued and `interval`
    /// has passed since `last_started`. The interval limits how often a turn
    /// syncs while it runs: once the `turn_end` record is queued the batch is
    /// taken at once. `None` when the phase is no longer `Logging`. A batch
    /// ends at the `turn_end` record because nothing is queued after it.
    pub(super) fn next_batch(
        &self,
        interval: Duration,
        last_started: Option<Instant>,
    ) -> Option<Vec<StoredEvent>> {
        enum Delay {
            Indefinite,
            For(Duration),
        }
        let mut store = self.lock();
        loop {
            let delay = match &mut *store {
                EventStore::Logging(logging) if logging.pending.is_empty() => Delay::Indefinite,
                EventStore::Logging(logging) => {
                    let remaining = match logging.intake {
                        Intake::Sealed => Duration::ZERO,
                        Intake::Open => last_started
                            .map(|started| interval.saturating_sub(started.elapsed()))
                            .unwrap_or_default(),
                    };
                    if remaining.is_zero() {
                        logging.pending_bytes = 0;
                        return Some(std::mem::take(&mut logging.pending));
                    }
                    Delay::For(remaining)
                }
                _ => return None,
            };
            store = match delay {
                Delay::Indefinite => self
                    .wake
                    .wait(store)
                    .unwrap_or_else(|poison| poison.into_inner()),
                Delay::For(remaining) => {
                    self.wake
                        .wait_timeout(store, remaining)
                        .unwrap_or_else(|poison| poison.into_inner())
                        .0
                }
            };
        }
    }

    /// Called after `append` returned: wakes the readers, and moves to
    /// `Logged` when the batch ended the segment. False when the writer
    /// thread has nothing more to do.
    pub(super) fn after_append(&self, ended: bool) -> bool {
        let keep_going = {
            let mut store = self.lock();
            match &mut *store {
                EventStore::Logging(logging) if ended => {
                    let log = logging.log.clone();
                    *store = EventStore::Logged(log);
                    false
                }
                EventStore::Logging(_) => true,
                _ => false,
            }
        };
        self.bump();
        keep_going
    }

    /// `Logging` becomes `Failed`: the queue is dropped, the writer thread
    /// and the readers are woken, and the failure is logged and counted once.
    pub(super) fn fail(&self, error: &str) {
        let report = self.lock().fail();
        if let Some(report) = report {
            self.wake.notify_all();
            self.bump();
            report.report(error);
        }
    }

    /// The turn value was dropped. A `Logging` store whose intake is sealed
    /// is left as it is: the `turn_end` record is queued and the writer
    /// thread, which holds the hub, appends the rest. A `Logging` store whose
    /// intake is open becomes `Failed` without a report: the turn never
    /// ended and no reader exists any more.
    pub(super) fn abandon(&self) {
        {
            let mut store = self.lock();
            match &*store {
                EventStore::Logging(logging) if logging.intake == Intake::Open => {
                    let _ = store.fail();
                }
                _ => return,
            }
        }
        self.wake.notify_all();
    }
}

/// The frames of `events` from sequence `after`. The stream is finished
/// exactly when `intake` is `Sealed`.
fn memory_page(events: &[StoredEvent], intake: Intake, after: u64) -> EventPage {
    let start = usize::try_from(after).unwrap_or(usize::MAX);
    let frames = events
        .get(start..)
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(offset, event)| EventFrame {
            sequence: after + offset as u64,
            event_type: event.event_type.clone(),
            json: event.json.clone(),
        })
        .collect();
    EventPage {
        frames,
        state: match intake {
            Intake::Open => StreamState::Open,
            Intake::Sealed => StreamState::Finished,
        },
    }
}
