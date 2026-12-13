//! Session-specific keys and entry IDs over the shared native filesystem layer.

#![allow(unsafe_code)]

use otto_core::session::PiError;
pub(crate) use otto_fs::*;
use std::io;

/// Four random bytes, hex encoded, avoiding any id in `seen`. A fresh Pi entry
/// id, including the 1024-attempt ceiling.
pub(crate) fn new_pi_entry_id(seen: &std::collections::HashSet<String>) -> Result<String, PiError> {
    for _ in 0..1024 {
        let mut buffer = [0u8; 4];
        // SAFETY: buffer is 4 writable bytes and 4 is well under the 256-byte
        // getentropy limit.
        if unsafe { libc::getentropy(buffer.as_mut_ptr().cast(), buffer.len()) } < 0 {
            return Err(PiError::other(io::Error::last_os_error()));
        }
        let id = buffer
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if !seen.contains(&id) {
            return Ok(id);
        }
    }
    Err(PiError::other(
        "could not generate a collision-free session entry id",
    ))
}

/// The session error for a workspace identity failure, with the same text
/// and kind the session store reported before the identity moved to
/// `otto_workspace`.
pub(crate) fn workspace_error(error: otto_workspace::Error) -> PiError {
    match error {
        otto_workspace::Error::InvalidIdentity => PiError::invalid(error),
        otto_workspace::Error::Other(message) => PiError::other(message),
    }
}
