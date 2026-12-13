//! Random hex string for temporary file names.

use std::io;

/// `N` random bytes from the operating system, lowercase hex encoded.
pub fn random_hex<const N: usize>() -> io::Result<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(format!("getrandom: {error}")))?;
    Ok(hex::encode(bytes))
}
