//! The holders of a root: the work that runs while the root's active-time
//! clock runs.
//!
//! A [`Holder`] is one `Agent` run on the root: a root turn, an approval
//! continuation, a sub-agent turn, a wake turn or a
//! follow-up turn. It is a guard: the clock counts the holder from
//! [`RootBudget::enter`] until the guard is dropped, including by an early
//! return, a cancellation or a panic.
//!
//! While a holder blocks on a user decision it holds a
//! [`UserPause`](otto_core::budget::UserPause). A holder counts as waiting
//! once, however many pauses it holds at the same time (two tool calls of one
//! batch can both wait). The pause is taken from a [`HolderHandle`], which the
//! tools of the run reach through
//! [`otto_core::operation::OperationControl::holder`]. The handle and the pause
//! guard are in `otto-core`. This module implements the
//! [`HolderControl`] they call.

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use otto_core::budget::{HolderControl, HolderHandle};

use super::RootBudget;
use super::clock::Change;

/// What one holder contributes to the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HolderPhase {
    /// Running and not waiting.
    Running,
    /// Running, with this many pauses open.
    Waiting { pauses: NonZeroU32 },
    /// The holder ended. Pauses that are still open do nothing.
    Left,
}

#[derive(Debug)]
struct HolderShared {
    root: RootBudget,
    phase: Mutex<HolderPhase>,
}

impl HolderShared {
    fn phase(&self) -> MutexGuard<'_, HolderPhase> {
        self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl HolderControl for HolderShared {
    fn begin_pause(&self) {
        let mut phase = self.phase();
        match *phase {
            HolderPhase::Running => {
                *phase = HolderPhase::Waiting {
                    pauses: NonZeroU32::MIN,
                };
                self.root.change_clock(Change::Wait);
            }
            HolderPhase::Waiting { pauses } => {
                *phase = HolderPhase::Waiting {
                    pauses: pauses.saturating_add(1),
                };
            }
            HolderPhase::Left => {}
        }
    }

    fn end_pause(&self) {
        let mut phase = self.phase();
        match *phase {
            HolderPhase::Waiting { pauses } => match NonZeroU32::new(pauses.get() - 1) {
                Some(pauses) => *phase = HolderPhase::Waiting { pauses },
                None => {
                    *phase = HolderPhase::Running;
                    self.root.change_clock(Change::Resume);
                }
            },
            HolderPhase::Running | HolderPhase::Left => {}
        }
    }
}

/// One running holder of a root. Dropping it ends the holder.
#[derive(Debug)]
pub struct Holder(Arc<HolderShared>);

impl Holder {
    pub(super) fn enter(root: &RootBudget) -> Self {
        root.change_clock(Change::Enter);
        Self(Arc::new(HolderShared {
            root: root.clone(),
            phase: Mutex::new(HolderPhase::Running),
        }))
    }

    /// A handle from which the run's tools take [`UserPause`]s.
    pub fn handle(&self) -> HolderHandle {
        HolderHandle::new(Arc::clone(&self.0) as Arc<dyn HolderControl>)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let mut phase = self.0.phase();
        let waiting = match *phase {
            HolderPhase::Running => false,
            HolderPhase::Waiting { .. } => true,
            HolderPhase::Left => return,
        };
        *phase = HolderPhase::Left;
        self.0.root.change_clock(Change::Leave { waiting });
    }
}
