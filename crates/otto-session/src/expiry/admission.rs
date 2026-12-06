//! Read-time admission for session families, independent of the collection schedule.

use std::fs::Metadata;
use std::io;
use std::path::Path;
use std::time::SystemTime;

use otto_core::session::{PiError, PiErrorKind};

use super::{claimed, family_expired, family_expired_for_write, family_expired_locked};

/// Checks retention without changing any activity timestamps or taking ownership.
/// A successful check alone does not authorize a subsequent writer mutation.
pub(crate) fn admit(path: &Path) -> io::Result<()> {
    check(path, || family_expired(path, SystemTime::now()))
}

/// Admits a snapshot and confirms collection did not already unlink or
/// replace the descriptor's name during the check.
pub(crate) fn admit_read(path: &Path, opened: &Metadata) -> Result<(), PiError> {
    super::admit(path).map_err(admission_error)?;
    let current = std::fs::symlink_metadata(path).map_err(admission_error)?;
    if !current.is_file()
        || crate::fsops::file_identity(opened) != crate::fsops::file_identity(&current)
    {
        return Err(PiError::invalid("session replaced before read"));
    }
    Ok(())
}

/// Preflights a writer attempt before it can mutate lease or journal state.
pub(crate) fn admit_writer(path: &Path) -> io::Result<()> {
    check(path, || family_expired_for_write(path, SystemTime::now()))
}

/// Rechecks retention with the caller's journal already locked exclusively.
/// `locked` must identify that same journal, not a newly opened path.
pub(crate) fn admit_locked(path: &Path, locked: &Metadata) -> io::Result<()> {
    check(path, || {
        family_expired_locked(path, SystemTime::now(), locked)
    })
}

fn check(path: &Path, expired: impl FnOnce() -> io::Result<bool>) -> io::Result<()> {
    if claimed(path)? || expired()? || claimed(path)? {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "session family expired",
        ));
    }
    Ok(())
}

pub(crate) fn admission_error(error: io::Error) -> PiError {
    match error.kind() {
        io::ErrorKind::NotFound => PiError::invalid(error.to_string()),
        io::ErrorKind::WouldBlock => PiError::with_message(
            PiErrorKind::Busy,
            format!("check session retention: {error}"),
        ),
        _ => PiError::other(format!("check session retention: {error}")),
    }
}

#[cfg(test)]
mod tests;
