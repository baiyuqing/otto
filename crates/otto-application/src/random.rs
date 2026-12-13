//! Random bytes from the operating system, for identifiers and nonces.

use std::io;

/// `N` raw bytes from the operating system's random source.
pub(crate) fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(format!("getrandom: {error}")))?;
    Ok(bytes)
}

/// `N` random bytes, lowercase hex encoded.
pub(crate) fn random_hex<const N: usize>() -> io::Result<String> {
    Ok(hex::encode(random_bytes::<N>()?))
}

/// 16 random bytes, lowercase hex encoded.
pub(crate) fn random_id() -> io::Result<String> {
    random_hex::<16>()
}
