//! The phase of a [`Lease`]: held, or one of three terminal phases.
//!
//! The phase is guarded by its own mutex, which is never held across file
//! I/O or while another lock is taken, so the watchdog never waits on a
//! blocked disk through it. The transitions are `Held` to `Released`,
//! `Held` to `Superseded`, `Held` to `Fenced` and `Superseded` to `Fenced`.
//! The last one exists because a successor epoch is only noticed by the
//! renewal thread or a caller of [`Lease::check`], while the process is
//! stopped by the watchdog, which then fences the superseded lease. A
//! `Released` or `Fenced` lease never changes. Each transition method
//! returns whether this call made the move, so a caller acts on the move
//! only once.

use super::*;

/// Where a lease is in its life.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LeasePhase {
    /// This process holds the lease and renews it.
    Held,
    /// This process released the lease, or deleted the session.
    Released,
    /// A successor epoch marker exists.
    Superseded,
    /// The watchdog stopped, or is stopping, this process; `reason` is the
    /// text of the lost-lease error.
    Fenced { reason: String },
}

impl Lease {
    pub(super) fn phase(&self) -> LeasePhase {
        self.phase.lock().unwrap().clone()
    }

    /// True while no transition out of `Held` happened.
    pub(super) fn is_held(&self) -> bool {
        matches!(*self.phase.lock().unwrap(), LeasePhase::Held)
    }

    /// `Held` to `Released`; false (nothing changed) in any other phase.
    pub(super) fn mark_released(&self) -> bool {
        self.transition(LeasePhase::Released)
    }

    /// `Held` to `Superseded`; false (nothing changed) in any other phase.
    pub(super) fn mark_superseded(&self) -> bool {
        self.transition(LeasePhase::Superseded)
    }

    /// `Held` or `Superseded` to `Fenced`; false (nothing changed) in any
    /// other phase. Only a caller that gets true stops the process.
    pub(super) fn mark_fenced(&self, reason: String) -> bool {
        let mut phase = self.phase.lock().unwrap();
        if !matches!(*phase, LeasePhase::Held | LeasePhase::Superseded) {
            return false;
        }
        *phase = LeasePhase::Fenced { reason };
        true
    }

    fn transition(&self, next: LeasePhase) -> bool {
        let mut phase = self.phase.lock().unwrap();
        if !matches!(*phase, LeasePhase::Held) {
            return false;
        }
        *phase = next;
        true
    }

    /// The error of a terminal phase; `None` while the lease is held.
    pub(super) fn terminal_error(&self) -> Option<String> {
        match self.phase() {
            LeasePhase::Held => None,
            LeasePhase::Released => Some("session lease released".to_string()),
            LeasePhase::Superseded => {
                Some(format!("session lease lost: {}", self.superseded_reason()))
            }
            LeasePhase::Fenced { reason } => Some(format!("session lease lost: {reason}")),
        }
    }
}
