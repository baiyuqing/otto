//! Random bytes from the operating system, for identifiers.

use std::io;

/// `N` random bytes, lowercase hex encoded.
pub(crate) fn random_hex<const N: usize>() -> io::Result<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(format!("getrandom: {error}")))?;
    Ok(hex::encode(bytes))
}

/// 16 random bytes, lowercase hex encoded.
pub(crate) fn random_id() -> io::Result<String> {
    random_hex::<16>()
}
