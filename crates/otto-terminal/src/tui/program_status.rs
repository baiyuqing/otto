//! OSC 7501 presentation state, owned by the interactive terminal UI only.
use otto_core::wire::events::{APPROVAL_DECIDED, APPROVAL_REQUESTED, WireEvent};
use otto_platform::program_status::{Completion, State};
use std::{
    collections::BTreeSet,
    io::{self, IsTerminal, Write},
};

/// The status last reported to the terminal. Only the blocked variant has
/// approval ids.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reported {
    Idle,
    Working,
    Done,
    Error,
    /// Waiting for these human approval requests (empty when blocked by a
    /// state set without ids).
    Blocked(BTreeSet<String>),
}

impl Reported {
    fn state(&self) -> State {
        match self {
            Self::Idle => State::Idle,
            Self::Working => State::Working,
            Self::Done => State::Done,
            Self::Error => State::Error,
            Self::Blocked(_) => State::BlockedPermission,
        }
    }

    fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked(_))
    }

    fn is_live(&self) -> bool {
        matches!(self, Self::Working | Self::Blocked(_))
    }
}

/// Where records are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sink {
    /// Records are discarded (no terminal, or a headless backend).
    Off,
    /// Records go to stdout.
    On,
    /// A write failed; records are discarded from then on.
    Failed,
}

#[derive(Debug)]
pub(super) struct Status {
    reported: Reported,
    /// Records not yet written, oldest first.
    pending: Vec<State>,
    sink: Sink,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            reported: Reported::Idle,
            pending: vec![State::Idle],
            sink: Sink::Off,
        }
    }
}

impl Status {
    /// The generic loops also serve TestBackend; only the real TUI entry points enable output.
    pub(super) fn enable(&mut self) {
        if self.sink != Sink::Failed {
            self.sink = if io::stdin().is_terminal() && io::stdout().is_terminal() {
                Sink::On
            } else {
                Sink::Off
            };
        }
    }

    pub(super) fn set(&mut self, state: State) {
        let next = match state {
            State::Idle => Reported::Idle,
            State::Working => Reported::Working,
            State::Done => Reported::Done,
            State::Error => Reported::Error,
            State::BlockedPermission => match &self.reported {
                Reported::Blocked(ids) => Reported::Blocked(ids.clone()),
                _ => Reported::Blocked(BTreeSet::new()),
            },
        };
        self.transition(next);
    }

    /// Stores `next` and queues a record when the reported state changes.
    fn transition(&mut self, next: Reported) {
        if self.reported.state() != next.state() {
            self.pending.push(next.state());
        }
        self.reported = next;
    }

    /// Adds `id` to the blocking requests.
    fn block_on(&mut self, id: &str) {
        let mut ids = match &self.reported {
            Reported::Blocked(ids) => ids.clone(),
            _ => BTreeSet::new(),
        };
        ids.insert(id.to_owned());
        self.transition(Reported::Blocked(ids));
    }

    /// Removes `id`; the last removal returns the status to working.
    fn unblock(&mut self, id: &str) {
        if let Reported::Blocked(ids) = &self.reported {
            let mut ids = ids.clone();
            ids.remove(id);
            self.transition(if ids.is_empty() {
                Reported::Working
            } else {
                Reported::Blocked(ids)
            });
        }
    }

    pub(super) fn observe(&mut self, event: &WireEvent) {
        if let Some(request) = &event.approval {
            if request.is_human_pending() {
                self.block_on(&request.id);
            } else {
                self.unblock(&request.id);
            }
            return;
        }
        match event.event_type.as_str() {
            "agent_started" => self.set(State::Working),
            APPROVAL_REQUESTED => self.block_on(&event.approval_id),
            APPROVAL_DECIDED => self.unblock(&event.approval_id),
            _ => {}
        }
    }

    /// Authoritative pending requests, independent of which feature panel is visible.
    pub(super) fn approvals(&mut self, ids: BTreeSet<String>, busy: bool) {
        if !ids.is_empty() {
            self.transition(Reported::Blocked(ids));
        } else if self.reported.is_blocked() {
            self.transition(if busy {
                Reported::Working
            } else {
                Reported::Idle
            });
        }
    }

    pub(super) fn finish(&mut self, completion: Completion) {
        self.set(completion.into());
    }

    pub(super) fn flush_stdout(&mut self) {
        match self.sink {
            Sink::On => self.flush(&mut io::stdout().lock()),
            Sink::Off | Sink::Failed => self.pending.clear(),
        }
    }

    pub(super) fn flush(&mut self, writer: &mut impl Write) {
        if self.sink == Sink::Failed {
            self.pending.clear();
            return;
        }
        for state in self.pending.drain(..) {
            let value = match state {
                State::Idle => "idle",
                State::Working => "working",
                State::Done => "done",
                State::Error => "error",
                State::BlockedPermission => "blocked:kind=permission",
            };
            if write!(writer, "\x1b]7501;state={value}:app=otto\x1b\\")
                .and_then(|()| writer.flush())
                .is_err()
            {
                self.sink = Sink::Failed;
                break;
            }
        }
    }

    /// Transport loss or shutdown abandons live work, not a completed result.
    pub(super) fn abandon(&mut self) {
        if self.reported.is_live() {
            self.set(State::Idle);
        }
    }

    pub(super) fn suspend(&mut self) {
        if self.sink == Sink::Off {
            return;
        }
        self.flush_stdout();
        if self.reported.is_live() {
            self.pending.push(State::Idle);
            self.flush_stdout();
        }
    }

    pub(super) fn resume(&mut self) {
        // Alternate-screen transitions do not reset Rex's record.
        self.pending.push(self.reported.state());
    }
}

impl Drop for Status {
    fn drop(&mut self) {
        self.abandon();
        self.flush_stdout();
    }
}

#[cfg(test)]
#[path = "program_status_tests.rs"]
mod tests;
