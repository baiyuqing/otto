//! Random identifiers from the operating system.

use std::io;

/// 16 random bytes, lowercase hex encoded.
pub(super) fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(format!("getrandom: {error}")))?;
    Ok(hex::encode(bytes))
}
