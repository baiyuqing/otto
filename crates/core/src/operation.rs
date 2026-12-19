//! Operation-wide cancellation and deadline state.
//!
//! The owner computes time and updates the state. Core consumers only observe
//! a cancellation token, an optional remaining budget, and the typed reason an
//! operation must stop, keeping this contract free of clocks.

use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::model::OperationStopReason;

/// Shared control for every provider, compaction, and tool step in one
/// operation. Implementations must not reset the remaining budget between
/// calls.
pub trait OperationControl: Send + Sync {
    /// Token used to interrupt in-flight asynchronous work.
    fn cancellation_token(&self) -> &CancellationToken;

    /// Remaining operation budget, if the operation has a deadline.
    fn remaining(&self) -> Option<Duration>;

    /// Why the operation has already stopped. This is stable terminal state;
    /// reading it must not turn a completed operation into a timeout.
    fn stop_reason(&self) -> Option<OperationStopReason>;

    /// Checks whether new work may be admitted. Native implementations use
    /// this checkpoint to advance an expired absolute deadline into typed stop
    /// state before an effectful future is first polled.
    fn admission_stop_reason(&self) -> Option<OperationStopReason> {
        self.stop_reason()
    }

    /// The holder of the turn budget the operation runs for. A tool that blocks
    /// on a user decision takes a [`UserPause`](crate::budget::UserPause)
    /// from it, so the wait does not count against `max_duration`. `None` for
    /// an operation that is not part of a budgeted run.
    fn holder(&self) -> Option<&crate::budget::HolderHandle> {
        None
    }
}

/// Backward-compatible unlimited operation control. Cancellation of the token
/// is interpreted as an explicit user cancellation.
impl OperationControl for CancellationToken {
    fn cancellation_token(&self) -> &CancellationToken {
        self
    }

    fn remaining(&self) -> Option<Duration> {
        None
    }

    fn stop_reason(&self) -> Option<OperationStopReason> {
        self.is_cancelled()
            .then_some(OperationStopReason::UserCancellation)
    }

    fn admission_stop_reason(&self) -> Option<OperationStopReason> {
        self.stop_reason()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_token_is_an_unlimited_compatibility_control() {
        let token = CancellationToken::new();
        assert_eq!(token.remaining(), None);
        assert_eq!(OperationControl::stop_reason(&token), None);
        token.cancel();
        assert_eq!(
            OperationControl::stop_reason(&token),
            Some(OperationStopReason::UserCancellation)
        );
    }

    #[test]
    fn cancellation_token_control_returns_the_token_itself() {
        let token = CancellationToken::new();
        let control: &dyn OperationControl = &token;
        assert_eq!(control.admission_stop_reason(), None);
        token.cancel();
        assert!(control.cancellation_token().is_cancelled());
        assert_eq!(
            control.admission_stop_reason(),
            Some(OperationStopReason::UserCancellation)
        );
    }

    /// A control that implements only the required methods.
    struct Stopped(CancellationToken);

    impl OperationControl for Stopped {
        fn cancellation_token(&self) -> &CancellationToken {
            &self.0
        }
        fn remaining(&self) -> Option<Duration> {
            Some(Duration::ZERO)
        }
        fn stop_reason(&self) -> Option<OperationStopReason> {
            Some(OperationStopReason::Deadline)
        }
    }

    #[test]
    fn default_admission_check_reports_the_stop_reason() {
        let control = Stopped(CancellationToken::new());
        assert_eq!(
            control.admission_stop_reason(),
            Some(OperationStopReason::Deadline)
        );
        assert!(control.holder().is_none());
    }
}
