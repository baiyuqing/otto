//! OSC 7501 presentation state, owned by the interactive terminal UI only.
use crate::osc7501::{Completion, State};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use otto_events::{APPROVAL_DECIDED, APPROVAL_REQUESTED, WireEvent};
use std::{
    collections::BTreeSet,
    io::{self, IsTerminal, Write},
    num::NonZeroUsize,
};

/// Fixed title of the aggregated sub-agent record (`id=subagents`).
const SUBAGENTS_TITLE: &str = "Subagents";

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

/// The child record `id=subagents`: how many sub-agent tasks are queued or
/// running. It carries the count only, never a task or agent name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subagents {
    /// No child record is live in the terminal.
    None,
    /// A `working` child record with this count was reported.
    Running(NonZeroUsize),
}

impl Subagents {
    fn from_count(count: usize) -> Self {
        NonZeroUsize::new(count).map_or(Self::None, Self::Running)
    }
}

/// One record waiting to be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Record {
    /// The root record (no `id`).
    Root(State),
    /// `state=working:id=subagents` with the outstanding count.
    SubagentsRunning(NonZeroUsize),
    /// `state=clear:id=subagents`.
    SubagentsClear,
}

impl Record {
    fn write(self, writer: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Root(state) => {
                let value = match state {
                    State::Idle => "idle",
                    State::Working => "working",
                    State::Done => "done",
                    State::Error => "error",
                    State::BlockedPermission => "blocked:kind=permission",
                };
                write!(writer, "\x1b]7501;state={value}:app=otto\x1b\\")
            }
            Self::SubagentsRunning(count) => write!(
                writer,
                "\x1b]7501;state=working:id=subagents:app=otto:title={}:msg={}\x1b\\",
                BASE64.encode(SUBAGENTS_TITLE),
                BASE64.encode(format!("{count} active")),
            ),
            Self::SubagentsClear => write!(writer, "\x1b]7501;state=clear:id=subagents\x1b\\"),
        }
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
    /// The child record last reported.
    subagents: Subagents,
    /// Records not yet written, in the order they were produced.
    pending: Vec<Record>,
    sink: Sink,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            reported: Reported::Idle,
            subagents: Subagents::None,
            pending: vec![Record::Root(State::Idle)],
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
            self.pending.push(Record::Root(next.state()));
        }
        self.reported = next;
    }

    /// Reports the number of queued or running sub-agent tasks. A record is
    /// queued only when the count changes: `working` for a count of 1 or more,
    /// `clear` when it returns to 0.
    pub(super) fn subagents(&mut self, count: usize) {
        let next = Subagents::from_count(count);
        if next == self.subagents {
            return;
        }
        self.pending.push(match next {
            Subagents::Running(count) => Record::SubagentsRunning(count),
            Subagents::None => Record::SubagentsClear,
        });
        self.subagents = next;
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
        for record in self.pending.drain(..) {
            if record.write(writer).and_then(|()| writer.flush()).is_err() {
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
        self.clear_subagents();
    }

    /// Queues removal of a live child record and forgets it.
    fn clear_subagents(&mut self) {
        if self.subagents != Subagents::None {
            self.pending.push(Record::SubagentsClear);
            self.subagents = Subagents::None;
        }
    }

    pub(super) fn suspend(&mut self) {
        if self.sink == Sink::On {
            self.suspend_to(&mut io::stdout().lock());
        }
    }

    /// Writes what is pending, then `idle` for a live root record and a clear
    /// for a live child record: the shell owns the terminal while Otto is
    /// stopped. `resume` sends both again.
    fn suspend_to(&mut self, writer: &mut impl Write) {
        self.flush(writer);
        if self.reported.is_live() {
            self.pending.push(Record::Root(State::Idle));
        }
        if self.subagents != Subagents::None {
            self.pending.push(Record::SubagentsClear);
        }
        self.flush(writer);
    }

    pub(super) fn resume(&mut self) {
        // Alternate-screen transitions do not reset Rex's record.
        self.pending.push(Record::Root(self.reported.state()));
        if let Subagents::Running(count) = self.subagents {
            self.pending.push(Record::SubagentsRunning(count));
        }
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

#[cfg(test)]
#[path = "program_status_sink_tests.rs"]
mod sink_tests;
