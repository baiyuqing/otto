//! The record lifecycle phase and its rebind requirement.

use super::RecordState;

/// The record's lifecycle phase. Every non-active phase carries whether the
/// evidence condition changed and the record must be rebound before it can
/// become active again; an active record carries no such requirement, so
/// "active and requires rebinding" cannot be constructed.
///
/// The requirement is stored in the record file as the metadata entry
/// [`evidence::CONDITION_CHANGED`](super::evidence::CONDITION_CHANGED); that
/// entry is converted at the load/save boundary and never appears in
/// `Record::metadata`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RecordPhase {
    #[default]
    Active,
    NeedsReview {
        rebind_required: bool,
    },
    Superseded {
        rebind_required: bool,
    },
    Retracted {
        rebind_required: bool,
    },
}

/// A phase change to `Active` was refused because the record must be rebound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebindRequired;

impl RecordPhase {
    pub fn state(self) -> RecordState {
        match self {
            RecordPhase::Active => RecordState::Active,
            RecordPhase::NeedsReview { .. } => RecordState::NeedsReview,
            RecordPhase::Superseded { .. } => RecordState::Superseded,
            RecordPhase::Retracted { .. } => RecordState::Retracted,
        }
    }

    /// Whether the record must be rebound with explicit evidence and
    /// applicability before it can become active.
    pub fn rebind_required(self) -> bool {
        match self {
            RecordPhase::Active => false,
            RecordPhase::NeedsReview { rebind_required }
            | RecordPhase::Superseded { rebind_required }
            | RecordPhase::Retracted { rebind_required } => rebind_required,
        }
    }

    /// The phase in `state`. A rebind requirement is kept by a non-active
    /// target; the active target is refused while the requirement is set.
    pub fn in_state(self, state: RecordState) -> std::result::Result<Self, RebindRequired> {
        let rebind_required = self.rebind_required();
        Ok(match state {
            RecordState::Active => return self.activated(),
            RecordState::NeedsReview => RecordPhase::NeedsReview { rebind_required },
            RecordState::Superseded => RecordPhase::Superseded { rebind_required },
            RecordState::Retracted => RecordPhase::Retracted { rebind_required },
        })
    }

    /// `Active`, or an error while the record must be rebound.
    pub fn activated(self) -> std::result::Result<Self, RebindRequired> {
        if self.rebind_required() {
            Err(RebindRequired)
        } else {
            Ok(RecordPhase::Active)
        }
    }

    /// `NeedsReview` with the rebind requirement set.
    pub fn needs_rebind(self) -> Self {
        RecordPhase::NeedsReview {
            rebind_required: true,
        }
    }

    /// The same phase with the rebind requirement cleared.
    pub fn rebound(self) -> Self {
        match self {
            RecordPhase::Active => RecordPhase::Active,
            RecordPhase::NeedsReview { .. } => RecordPhase::NeedsReview {
                rebind_required: false,
            },
            RecordPhase::Superseded { .. } => RecordPhase::Superseded {
                rebind_required: false,
            },
            RecordPhase::Retracted { .. } => RecordPhase::Retracted {
                rebind_required: false,
            },
        }
    }
}

impl From<RecordState> for RecordPhase {
    /// The phase without a rebind requirement.
    fn from(state: RecordState) -> Self {
        match state {
            RecordState::Active => RecordPhase::Active,
            RecordState::NeedsReview => RecordPhase::NeedsReview {
                rebind_required: false,
            },
            RecordState::Superseded => RecordPhase::Superseded {
                rebind_required: false,
            },
            RecordState::Retracted => RecordPhase::Retracted {
                rebind_required: false,
            },
        }
    }
}
