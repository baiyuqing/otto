//! The admission checkpoint turns an expired absolute deadline into typed
//! stop state (`OperationControl::admission_stop_reason`).

use super::{Control, Deadline};
use otto_core::model::OperationStopReason;
use otto_core::operation::OperationControl;
use std::time::Duration;

#[tokio::test(start_paused = true)]
async fn admission_at_the_deadline_records_a_deadline_stop_and_cancels() {
    let control = Control::new(Deadline::after(Duration::from_secs(5)));
    assert_eq!(control.admission_stop_reason(), None);
    assert!(!control.cancellation_token().is_cancelled());

    tokio::time::advance(Duration::from_secs(5)).await;
    // Reading the terminal state alone must not turn the operation into a timeout.
    assert_eq!(control.stop_reason(), None);
    assert!(!control.cancellation_token().is_cancelled());

    assert_eq!(
        control.admission_stop_reason(),
        Some(OperationStopReason::Deadline)
    );
    assert_eq!(control.stop_reason(), Some(OperationStopReason::Deadline));
    assert!(control.cancellation_token().is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn admission_after_the_deadline_keeps_an_earlier_stop_reason() {
    let control = Control::new(Deadline::after(Duration::from_secs(1)));
    control.stop(OperationStopReason::UserCancellation);
    tokio::time::advance(Duration::from_secs(2)).await;

    assert_eq!(
        control.admission_stop_reason(),
        Some(OperationStopReason::UserCancellation)
    );
}

#[test]
fn admission_without_a_deadline_admits_work() {
    let control = Control::new(Deadline::unlimited());

    assert_eq!(control.admission_stop_reason(), None);
    assert!(!control.cancellation_token().is_cancelled());
}
