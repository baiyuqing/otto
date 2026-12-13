//! Session admission and the HTTP-visible turn bookkeeping, separate from
//! replay. Which turn, compaction or wake turn runs, and which inputs wait, is
//! owned by the session's [`otto_controller::TurnScheduler`].

use super::*;

#[derive(Default)]
enum SessionAdmission {
    #[default]
    Open,
    Closing,
}

#[derive(Default)]
pub(super) struct SessionState {
    admission: SessionAdmission,
    last_turn: Option<Arc<Turn>>,
    pub(super) waiting: Option<WaitingApproval>,
    pub(super) decided: VecDeque<String>,
}

impl SessionState {
    pub(super) fn is_closing(&self) -> bool {
        matches!(self.admission, SessionAdmission::Closing)
    }

    pub(super) fn last_turn(&self) -> Option<&Arc<Turn>> {
        self.last_turn.as_ref()
    }

    /// Makes `turn` the session's latest one. Call it when the turn starts
    /// running.
    pub(super) fn set_last_turn(&mut self, turn: Arc<Turn>) {
        self.last_turn = Some(turn);
    }

    /// Seals admission permanently. The scheduler keeps ownership of what
    /// runs until it settles, and [`OpenSession::cancel_work`] closes it.
    pub(super) fn begin_close(&mut self) {
        self.admission = SessionAdmission::Closing;
        if let Some(turn) = &self.last_turn {
            turn.cancel();
        }
    }

    pub(super) fn remember_decided(&mut self, id: &str) {
        if self.decided.iter().any(|known| known == id) {
            return;
        }
        if self.decided.len() == REMEMBERED_DECISIONS {
            self.decided.pop_front();
        }
        self.decided.push_back(id.to_string());
    }
}
