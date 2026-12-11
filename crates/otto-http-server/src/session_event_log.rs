//! The event log of one open session, opened on first use.
//!
//! [`SessionEventLog`] gives the writer thread of every turn of a session and
//! the routes that read older turns the same [`EventLog`] instance. Opening
//! the log recovers an unended newest segment, which must happen before a
//! new segment begins; the writer thread calls [`SessionEventLog::open`]
//! before it begins a segment, and the cache returns that instance afterwards.
//!
//! The controller can replace its session, which changes the session file
//! path. The cached log is keyed by that path and is opened again when the
//! path differs, so a log of a displaced session is never used for the new one.
//!
//! The log checks the writer authority before every write through
//! [`LiveOwnership`], which asks the controller for its current lease at each
//! check. A store that acquires its lease on its first durable write, and a
//! session the controller replaced, are therefore covered without reopening
//! the log.
//!
//! [`SessionEventLog::open`] and [`SessionEventLog::find_turn`] perform
//! blocking file I/O. Call them from a dedicated thread or from
//! `tokio::task::spawn_blocking`.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use otto_runtime::app::Controller;
use otto_runtime::metrics::Metrics;
use otto_session::WriterOwnership;
use otto_session::event_log::{EventLog, EventLogError};
use tokio::sync::watch;

/// The most serialized event bytes one turn holds while they wait for the
/// writer thread. A turn that exceeds it stops being logged.
pub(crate) const MAX_PENDING_BYTES: usize = 8 << 20;

/// The default bounds of the session stream routes; see [`StreamLimits`].
pub(crate) const MAX_STREAM_READ_BYTES: usize = 1 << 20;
const LONG_POLL_TIMEOUT: Duration = Duration::from_secs(30);
const SSE_LIFETIME: Duration = Duration::from_secs(60);
const SEGMENT_WAIT: Duration = Duration::from_secs(5);

/// The bounds of one response of the session stream routes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StreamLimits {
    /// The most record bytes one read returns (a read returns at least one
    /// record when one is available).
    pub(crate) max_read_bytes: usize,
    /// How long a long-poll waits for data before it answers `204`.
    pub(crate) long_poll_timeout: Duration,
    /// How long an SSE connection stays open before the server closes it.
    pub(crate) sse_lifetime: Duration,
    /// How long a turn stream request waits for the segment of a turn that
    /// has not created it yet.
    pub(crate) segment_wait: Duration,
}

impl Default for StreamLimits {
    fn default() -> Self {
        Self {
            max_read_bytes: MAX_STREAM_READ_BYTES,
            long_poll_timeout: LONG_POLL_TIMEOUT,
            sse_lifetime: SSE_LIFETIME,
            segment_wait: SEGMENT_WAIT,
        }
    }
}

/// `[server].event_sync_interval` and `[server].event_retention`, plus the
/// registry that counts event log failures.
#[derive(Clone)]
pub(crate) struct EventLogSettings {
    /// The shortest time between the starts of two syncs of one turn's
    /// segment. Zero means no minimum gap.
    pub(crate) sync_interval: Duration,
    /// How long an ended segment is kept; `None` keeps every segment.
    pub(crate) retention: Option<Duration>,
    pub(crate) metrics: Arc<Metrics>,
}

/// How many turns of one session are in the `Logging` phase: their events are
/// queued or not yet durable. The count is a `watch` value so a caller can
/// wait until it is zero.
#[derive(Debug)]
pub(crate) struct LoggingCount {
    turns: watch::Sender<usize>,
}

impl LoggingCount {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            turns: watch::channel(0).0,
        })
    }

    /// Counts one more turn until the returned ticket is dropped.
    pub(crate) fn ticket(self: &Arc<Self>) -> Ticket {
        self.turns.send_modify(|turns| *turns += 1);
        Ticket {
            count: Arc::clone(self),
        }
    }

    pub(crate) fn turns(&self) -> usize {
        *self.turns.borrow()
    }

    /// Waits until no turn is in the `Logging` phase. False when `timeout`
    /// passed first. Returns without waiting when the count is already zero.
    pub(crate) async fn settled(&self, timeout: Duration) -> bool {
        if self.turns() == 0 {
            return true;
        }
        let mut turns = self.turns.subscribe();
        tokio::time::timeout(timeout, turns.wait_for(|turns| *turns == 0))
            .await
            .is_ok_and(|waited| waited.is_ok())
    }
}

/// Holds one turn in a [`LoggingCount`] while it exists. The `Logging` phase
/// owns it, so the count drops, under the hub's lock, at the transition out
/// of that phase.
#[derive(Debug)]
pub(crate) struct Ticket {
    count: Arc<LoggingCount>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.count
            .turns
            .send_modify(|turns| *turns = turns.saturating_sub(1));
    }
}

/// The controller's current writer authority, read at every check.
#[derive(Debug)]
struct LiveOwnership {
    ctrl: Weak<Controller>,
}

impl WriterOwnership for LiveOwnership {
    /// Fails when the controller is gone. A session without a lease, such as
    /// one whose store holds none, passes.
    fn check(&self) -> Result<(), String> {
        let ctrl = self
            .ctrl
            .upgrade()
            .ok_or_else(|| "the session is closed".to_string())?;
        match ctrl.session_writer_ownership() {
            Some(ownership) => ownership.check(),
            None => Ok(()),
        }
    }

    /// The event log never releases the session's lease.
    fn release(&self) -> Result<(), String> {
        Ok(())
    }
}

/// The cached log and the session file path it was opened for.
enum Cache {
    Unopened,
    Opened { path: String, log: EventLog },
}

pub(crate) struct SessionEventLog {
    /// Weak, so a turn that outlives its session does not keep the
    /// controller alive.
    ctrl: Weak<Controller>,
    settings: EventLogSettings,
    cache: Mutex<Cache>,
    logging: Arc<LoggingCount>,
    /// [`MAX_PENDING_BYTES`]; a field so a test can lower it.
    pending_limit: AtomicUsize,
    /// Incremented after every `append` of any turn of the session returned,
    /// so after the appended records are durable. Stream readers wait on it.
    appended: watch::Sender<u64>,
    /// [`StreamLimits::default`]; a field so a test can lower it.
    stream_limits: Mutex<StreamLimits>,
    /// Replaces the controller's writer authority when a test sets it.
    #[cfg(test)]
    ownership: Mutex<Option<Arc<dyn WriterOwnership>>>,
    /// Calls of `SegmentWriter::append` made through this session's log.
    #[cfg(test)]
    appends: std::sync::atomic::AtomicU64,
}

impl std::fmt::Debug for SessionEventLog {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionEventLog")
            .finish_non_exhaustive()
    }
}

impl SessionEventLog {
    pub(crate) fn new(ctrl: &Arc<Controller>, settings: EventLogSettings) -> Self {
        Self {
            ctrl: Arc::downgrade(ctrl),
            settings,
            cache: Mutex::new(Cache::Unopened),
            logging: LoggingCount::new(),
            pending_limit: AtomicUsize::new(MAX_PENDING_BYTES),
            appended: watch::channel(0).0,
            stream_limits: Mutex::new(StreamLimits::default()),
            #[cfg(test)]
            ownership: Mutex::new(None),
            #[cfg(test)]
            appends: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub(crate) fn sync_interval(&self) -> Duration {
        self.settings.sync_interval
    }

    pub(crate) fn metrics(&self) -> &Arc<Metrics> {
        &self.settings.metrics
    }

    /// Counts a turn that starts logging until the ticket is dropped.
    pub(crate) fn ticket(&self) -> Ticket {
        self.logging.ticket()
    }

    /// True while a turn of the session is in the `Logging` phase.
    pub(crate) fn logging(&self) -> bool {
        self.logging.turns() > 0
    }

    /// Waits until no turn of the session is in the `Logging` phase, at most
    /// `timeout`. False when the timeout passed first.
    pub(crate) async fn settled(&self, timeout: Duration) -> bool {
        self.logging.settled(timeout).await
    }

    pub(crate) fn pending_limit(&self) -> usize {
        self.pending_limit.load(Ordering::Relaxed)
    }

    /// True when the session's turns are logged: the session has a file or
    /// can get one. A session without persistence (`--no-session`) has no
    /// turn queue journal, which is the signal used here, and its turns keep
    /// their events in memory.
    pub(crate) fn persists(&self) -> bool {
        self.ctrl
            .upgrade()
            .is_some_and(|ctrl| ctrl.turn_queue().is_some())
    }

    /// The session's event log, opened on first use. `Ok(None)` while the
    /// session has no file yet, and after the controller is gone. Blocking.
    pub(crate) fn open(&self) -> Result<Option<EventLog>, EventLogError> {
        let Some(ctrl) = self.ctrl.upgrade() else {
            return Ok(None);
        };
        let path = ctrl.session_file_path();
        if path.is_empty() {
            return Ok(None);
        }
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Cache::Opened { path: opened, log } = &*cache
            && *opened == path
        {
            return Ok(Some(log.clone()));
        }
        let log = EventLog::open(Path::new(&path), self.ownership(), self.settings.retention)?;
        *cache = Cache::Opened {
            path,
            log: log.clone(),
        };
        Ok(Some(log))
    }

    /// The log when it holds a retained segment of `turn_id`. Blocking.
    pub(crate) fn find_turn(&self, turn_id: &str) -> Result<Option<EventLog>, EventLogError> {
        Ok(self
            .open()?
            .filter(|log| log.turn_segment(turn_id).is_some()))
    }

    /// The authority the log checks before every write: the controller's
    /// current lease, unless a test replaced it.
    fn ownership(&self) -> Option<Arc<dyn WriterOwnership>> {
        #[cfg(test)]
        {
            let replaced = self
                .ownership
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            if replaced.is_some() {
                return replaced;
            }
        }
        Some(Arc::new(LiveOwnership {
            ctrl: self.ctrl.clone(),
        }))
    }

    /// A receiver that observes every [`SessionEventLog::notify_appended`]
    /// after this call. Subscribe before reading, so an append between the
    /// read and the wait is not missed.
    pub(crate) fn subscribe_appends(&self) -> watch::Receiver<u64> {
        self.appended.subscribe()
    }

    /// Wakes the stream readers. The writer thread calls it after `append`
    /// returned.
    pub(crate) fn notify_appended(&self) {
        self.appended.send_modify(|version| *version += 1);
    }

    /// How many stream readers hold a subscription, for the tests that start
    /// an append only after a reader began waiting.
    #[cfg(test)]
    pub(crate) fn subscribed_readers(&self) -> usize {
        self.appended.receiver_count()
    }

    pub(crate) fn stream_limits(&self) -> StreamLimits {
        *self
            .stream_limits
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Replaces the stream limits.
    #[cfg(test)]
    pub(crate) fn set_stream_limits(&self, limits: StreamLimits) {
        *self
            .stream_limits
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = limits;
    }

    /// Counts one `append` call, for the tests that observe batching.
    pub(crate) fn note_append(&self) {
        #[cfg(test)]
        self.appends.fetch_add(1, Ordering::SeqCst);
    }

    /// Lowers the pending queue limit.
    #[cfg(test)]
    pub(crate) fn set_pending_limit(&self, limit: usize) {
        self.pending_limit.store(limit, Ordering::Relaxed);
    }

    /// Makes the next [`SessionEventLog::open`] check `ownership` before every
    /// write. Call before the first turn of the session.
    #[cfg(test)]
    pub(crate) fn set_ownership(&self, ownership: Arc<dyn WriterOwnership>) {
        *self
            .ownership
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(ownership);
    }

    /// How many `append` calls the session's turns made.
    #[cfg(test)]
    pub(crate) fn append_count(&self) -> u64 {
        self.appends.load(Ordering::SeqCst)
    }
}
