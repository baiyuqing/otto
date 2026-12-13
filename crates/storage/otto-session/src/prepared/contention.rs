//! Preserve native ownership failures across the session repository boundary.
use crate::lease::AcquireError;
use otto_core::session::{PiError, PiErrorKind};

pub(super) fn lock_error(error: std::io::Error) -> PiError {
    let kind = if error.kind() == std::io::ErrorKind::WouldBlock {
        PiErrorKind::Busy
    } else {
        PiErrorKind::Other
    };
    PiError::with_message(kind, format!("lock session file: {error}"))
}

pub(super) fn lease_error(error: &AcquireError, otherwise: PiError) -> PiError {
    if matches!(error, AcquireError::Held(_)) {
        PiError::with_message(PiErrorKind::Busy, otherwise)
    } else {
        otherwise
    }
}
