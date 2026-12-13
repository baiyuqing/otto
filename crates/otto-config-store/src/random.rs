//! Random identifier for temporary configuration file names.

use std::io;

/// 16 random bytes from the operating system, lowercase hex encoded.
pub(crate) fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(format!("getrandom: {error}")))?;
    Ok(hex::encode(bytes))
}
