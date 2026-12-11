//! The lifecycle of one turn: queued, running, finished.
//!
//! [`Phase`] holds exactly the data each phase has. It changes only through
//! [`Phase::start`] and [`Phase::finish`], each called under the turn's state
//! lock:
//!
//! ```text
//! Queued --start--> Running --finish--> Finished
//! Queued --finish-------------------------^
//! ```
//!
//! A call that does not match the current phase changes nothing and says so
//! in its return value.

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use super::{TURN_CANCELED, TURN_ERROR, TURN_OK, TURN_QUEUED, TURN_RUNNING};

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Ok,
    /// The text is what the controller returned, already redacted.
    Error(String),
    Canceled,
}

impl TurnOutcome {
    /// The wire value of the outcome's status.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Ok => TURN_OK,
            Self::Error(_) => TURN_ERROR,
            Self::Canceled => TURN_CANCELED,
        }
    }

    /// The error text of the `turn_end` event and of the summary: the message
    /// of `Error`, empty otherwise.
    pub fn error_text(&self) -> &str {
        match self {
            Self::Error(message) => message,
            Self::Ok | Self::Canceled => "",
        }
    }
}

/// Where a turn is in its lifecycle.
#[derive(Debug)]
pub(super) enum Phase {
    /// Accepted and not started: waiting in the session's queue, or created
    /// and not yet started.
    Queued {
        since: DateTime<Utc>,
        since_instant: Instant,
    },
    Running {
        started_at: DateTime<Utc>,
        started: Instant,
        /// The session's history length when the turn started.
        history_start: usize,
    },
    Finished {
        outcome: TurnOutcome,
        /// The queue time for a turn that ended while queued.
        started_at: DateTime<Utc>,
        finished_at: DateTime<Utc>,
        /// From the start, or from the queue time for a turn that ended while
        /// queued.
        elapsed: Duration,
        /// `None`: the turn ended while queued.
        history_start: Option<usize>,
    },
}

impl Phase {
    pub(super) fn queued() -> Self {
        Self::Queued {
            since: Utc::now(),
            since_instant: Instant::now(),
        }
    }

    /// `Queued` becomes `Running`; the start time counts from here. False,
    /// and nothing changes, in any other phase.
    pub(super) fn start(&mut self, history_len: usize) -> bool {
        if !matches!(self, Self::Queued { .. }) {
            return false;
        }
        *self = Self::Running {
            started_at: Utc::now(),
            started: Instant::now(),
            history_start: history_len,
        };
        true
    }

    /// `Queued` or `Running` becomes `Finished`. False, and nothing changes,
    /// in `Finished`.
    pub(super) fn finish(&mut self, outcome: TurnOutcome) -> bool {
        let (started_at, elapsed, history_start) = match self {
            Self::Queued {
                since,
                since_instant,
            } => (*since, since_instant.elapsed(), None),
            Self::Running {
                started_at,
                started,
                history_start,
            } => (*started_at, started.elapsed(), Some(*history_start)),
            Self::Finished { .. } => return false,
        };
        *self = Self::Finished {
            outcome,
            started_at,
            finished_at: Utc::now(),
            elapsed,
            history_start,
        };
        true
    }

    pub(super) fn status(&self) -> &'static str {
        match self {
            Self::Queued { .. } => TURN_QUEUED,
            Self::Running { .. } => TURN_RUNNING,
            Self::Finished { outcome, .. } => outcome.status(),
        }
    }

    pub(super) fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub(super) fn is_finished(&self) -> bool {
        matches!(self, Self::Finished { .. })
    }

    /// The queue time while queued, then the start time.
    pub(super) fn started_at(&self) -> DateTime<Utc> {
        match self {
            Self::Queued { since, .. } => *since,
            Self::Running { started_at, .. } | Self::Finished { started_at, .. } => *started_at,
        }
    }

    pub(super) fn finished_at(&self) -> Option<DateTime<Utc>> {
        match self {
            Self::Finished { finished_at, .. } => Some(*finished_at),
            Self::Queued { .. } | Self::Running { .. } => None,
        }
    }

    pub(super) fn error_text(&self) -> &str {
        match self {
            Self::Finished { outcome, .. } => outcome.error_text(),
            Self::Queued { .. } | Self::Running { .. } => "",
        }
    }

    /// `None` while queued and for a turn that ended while queued.
    pub(super) fn history_start(&self) -> Option<usize> {
        match self {
            Self::Queued { .. } => None,
            Self::Running { history_start, .. } => Some(*history_start),
            Self::Finished { history_start, .. } => *history_start,
        }
    }

    /// The duration of a finished turn.
    pub(super) fn elapsed(&self) -> Option<Duration> {
        match self {
            Self::Finished { elapsed, .. } => Some(*elapsed),
            Self::Queued { .. } | Self::Running { .. } => None,
        }
    }
}
