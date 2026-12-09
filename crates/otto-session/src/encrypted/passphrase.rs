//! Passphrase draft v2: fixed Argon2id parameters, one random salt per file.
use argon2::{Algorithm, Argon2, Block, Params, Version};
use zeroize::Zeroizing;

use super::{CodecError, SessionKey};

const MARKER: [u8; 16] = *b"OTTOENC-DRAFT\0\x02\0";
const SALT_BYTES: usize = 16;
const PREFIX_BYTES: usize = MARKER.len() + SALT_BYTES;
const MAX_PASSPHRASE_BYTES: usize = 1024;

/// Length of the file marker that starts every passphrase container.
pub(crate) const PASSPHRASE_MARKER_BYTES: usize = MARKER.len();

/// Whether `input` starts with the passphrase container marker. Derives no key
/// and authenticates nothing: a file with the marker may still fail to open.
pub(crate) fn has_passphrase_marker(input: &[u8]) -> bool {
    input.starts_with(&MARKER)
}

pub(super) struct PassphrasePrefix([u8; PREFIX_BYTES]);

impl PassphrasePrefix {
    pub(super) fn generate() -> Result<Self, CodecError> {
        let mut bytes = [0; PREFIX_BYTES];
        bytes[..MARKER.len()].copy_from_slice(&MARKER);
        getrandom::fill(&mut bytes[MARKER.len()..]).map_err(|_| CodecError::RandomUnavailable)?;
        Ok(Self(bytes))
    }

    pub(super) fn parse(input: &[u8]) -> Result<Self, CodecError> {
        if !input.starts_with(&MARKER) {
            return Err(CodecError::Invalid);
        }
        let bytes = input
            .first_chunk::<PREFIX_BYTES>()
            .ok_or(CodecError::Invalid)?;
        Ok(Self(*bytes))
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub(super) fn derive_key(&self, passphrase: &[u8]) -> Result<SessionKey, CodecError> {
        if passphrase.is_empty() || passphrase.len() > MAX_PASSPHRASE_BYTES {
            return Err(CodecError::InvalidPassphrase);
        }
        // RFC 9106, section 4, second recommendation. The file does not
        // supply any work factors; only a known marker can select this KDF.
        let mut key = Zeroizing::new([0; 32]);
        let params =
            Params::new(64 * 1024, 3, 4, Some(key.len())).map_err(|_| CodecError::KeyDerivation)?;
        let mut memory = Zeroizing::new(Vec::new());
        memory
            .try_reserve_exact(params.block_count())
            .map_err(|_| CodecError::KeyDerivation)?;
        memory.resize(params.block_count(), Block::default());
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into_with_memory(
                passphrase,
                &self.0[MARKER.len()..],
                key.as_mut(),
                memory.as_mut_slice(),
            )
            .map_err(|_| CodecError::KeyDerivation)?;
        Ok(SessionKey(key))
    }
}
