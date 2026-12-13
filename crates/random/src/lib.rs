//! Random bytes from the operating system, and identifiers built from them.

use std::io;

/// `N` raw bytes from the operating system's random source.
pub fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(format!("getrandom: {error}")))?;
    Ok(bytes)
}

/// `N` random bytes, lowercase hex encoded (`2 * N` characters).
pub fn random_hex<const N: usize>() -> io::Result<String> {
    Ok(hex::encode(random_bytes::<N>()?))
}

/// A 128-bit random identifier: 32 lowercase hex characters.
pub fn random_id() -> io::Result<String> {
    random_hex::<16>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_lower_hex(text: &str) -> bool {
        text.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    #[test]
    fn random_bytes_has_the_requested_length() {
        assert_eq!(random_bytes::<0>().unwrap().len(), 0);
        assert_eq!(random_bytes::<8>().unwrap().len(), 8);
        assert_eq!(random_bytes::<32>().unwrap().len(), 32);
    }

    #[test]
    fn random_hex_is_lowercase_hex_of_twice_the_byte_count() {
        for text in [
            random_hex::<1>().unwrap(),
            random_hex::<8>().unwrap(),
            random_hex::<16>().unwrap(),
        ] {
            assert!(is_lower_hex(&text), "{text}");
        }
        assert_eq!(random_hex::<8>().unwrap().len(), 16);
        assert_eq!(random_hex::<16>().unwrap().len(), 32);
    }

    #[test]
    fn random_id_is_32_lowercase_hex_characters() {
        let id = random_id().unwrap();
        assert_eq!(id.len(), 32);
        assert!(is_lower_hex(&id), "{id}");
    }

    #[test]
    fn two_calls_return_different_values() {
        assert_ne!(random_bytes::<16>().unwrap(), random_bytes::<16>().unwrap());
        assert_ne!(random_hex::<16>().unwrap(), random_hex::<16>().unwrap());
        assert_ne!(random_id().unwrap(), random_id().unwrap());
    }
}
