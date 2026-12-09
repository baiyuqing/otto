//! Passphrase containers: fixed Argon2id parameters, one random salt per
//! session file.
//!
//! Draft v2 marks a session transcript: its key is Argon2id of the passphrase
//! and the file's salt. Draft v3 marks a sub-agent transcript: the file holds
//! its parent's salt, and its key is HKDF-SHA256 expanded from the parent's
//! Argon2id key with the child's session ID, so a child costs no Argon2id
//! derivation beyond its parent's.
use std::sync::Mutex;

use argon2::{Algorithm, Argon2, Block, Params, Version};
use zeroize::Zeroizing;

use super::{CodecError, SessionKey};

const MARKER: [u8; 16] = *b"OTTOENC-DRAFT\0\x02\0";
const CHILD_MARKER: [u8; 16] = *b"OTTOENC-DRAFT\0\x03\0";
const SALT_BYTES: usize = 16;
const PREFIX_BYTES: usize = MARKER.len() + SALT_BYTES;
const MAX_PASSPHRASE_BYTES: usize = 1024;
/// HKDF `info` prefix of a child key; the child's session ID follows.
const CHILD_KEY_INFO: &[u8] = b"otto-child-transcript-v1\0";
/// Upper bound on the Argon2id keys one [`PassphraseKeys`] retains. Past it
/// the oldest is dropped and derived again when needed.
const MAX_RETAINED_KEYS: usize = 256;

/// Length of the marker and salt that start every passphrase container.
pub(super) const PASSPHRASE_PREFIX_BYTES: usize = PREFIX_BYTES;

/// Length of the file marker that starts every passphrase container.
pub(crate) const PASSPHRASE_MARKER_BYTES: usize = MARKER.len();

/// Whether `input` starts with the session (draft v2) container marker.
/// Derives no key and authenticates nothing: a file with the marker may still
/// fail to open. A sub-agent container does not match.
pub(crate) fn has_passphrase_marker(input: &[u8]) -> bool {
    input.starts_with(&MARKER)
}

/// Which container a passphrase file is: a session transcript or a
/// sub-agent transcript keyed from its parent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassphraseKind {
    Session,
    Child,
}

impl PassphraseKind {
    fn marker(self) -> &'static [u8; 16] {
        match self {
            Self::Session => &MARKER,
            Self::Child => &CHILD_MARKER,
        }
    }
}

pub(super) struct PassphrasePrefix([u8; PREFIX_BYTES]);

impl PassphrasePrefix {
    /// A session prefix with a new random salt.
    pub(super) fn generate() -> Result<Self, CodecError> {
        let mut bytes = [0; PREFIX_BYTES];
        bytes[..MARKER.len()].copy_from_slice(&MARKER);
        getrandom::fill(&mut bytes[MARKER.len()..]).map_err(|_| CodecError::RandomUnavailable)?;
        Ok(Self(bytes))
    }

    /// The prefix of a sub-agent transcript of the session this prefix starts.
    pub(super) fn child(&self) -> Result<Self, CodecError> {
        if self.kind() != PassphraseKind::Session {
            return Err(CodecError::Invalid);
        }
        let mut bytes = self.0;
        bytes[..CHILD_MARKER.len()].copy_from_slice(&CHILD_MARKER);
        Ok(Self(bytes))
    }

    pub(super) fn parse(input: &[u8], kind: PassphraseKind) -> Result<Self, CodecError> {
        if !input.starts_with(kind.marker()) {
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

    fn kind(&self) -> PassphraseKind {
        if self.0.starts_with(&CHILD_MARKER) {
            PassphraseKind::Child
        } else {
            PassphraseKind::Session
        }
    }

    fn salt(&self) -> [u8; SALT_BYTES] {
        let mut salt = [0; SALT_BYTES];
        salt.copy_from_slice(&self.0[MARKER.len()..]);
        salt
    }
}

/// An Argon2id key and the salt it was derived with.
type DerivedKey = ([u8; SALT_BYTES], Zeroizing<[u8; 32]>);

/// A passphrase and the Argon2id keys derived from it, one per salt.
///
/// A session transcript and all its sub-agent transcripts share one salt, so
/// opening the children of an open session derives no further Argon2id key.
/// Derivation holds the lock, so two threads never derive the same salt at
/// once. Keys are zeroized when dropped; Debug output is redacted.
pub struct PassphraseKeys {
    passphrase: Zeroizing<Vec<u8>>,
    derived: Mutex<Vec<DerivedKey>>,
    #[cfg(test)]
    derivations: std::sync::atomic::AtomicUsize,
}

impl std::fmt::Debug for PassphraseKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PassphraseKeys([REDACTED])")
    }
}

impl PassphraseKeys {
    /// Takes a passphrase of 1 to 1024 bytes.
    pub fn new(passphrase: Zeroizing<Vec<u8>>) -> Result<Self, CodecError> {
        if passphrase.is_empty() || passphrase.len() > MAX_PASSPHRASE_BYTES {
            return Err(CodecError::InvalidPassphrase);
        }
        Ok(Self {
            passphrase,
            derived: Mutex::new(Vec::new()),
            #[cfg(test)]
            derivations: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// The Argon2id derivations this value has run.
    #[cfg(test)]
    pub(crate) fn derivations(&self) -> usize {
        self.derivations.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The key of the file that `prefix` starts and whose session ID is `id`.
    pub(super) fn key(
        &self,
        prefix: &PassphrasePrefix,
        id: &str,
    ) -> Result<SessionKey, CodecError> {
        let session = self.session_key(prefix.salt())?;
        match prefix.kind() {
            PassphraseKind::Session => Ok(SessionKey(session)),
            PassphraseKind::Child => {
                let hkdf = hkdf::Hkdf::<sha2::Sha256>::from_prk(session.as_ref())
                    .map_err(|_| CodecError::KeyDerivation)?;
                let mut key = Zeroizing::new([0; 32]);
                hkdf.expand_multi_info(&[CHILD_KEY_INFO, id.as_bytes()], key.as_mut())
                    .map_err(|_| CodecError::KeyDerivation)?;
                Ok(SessionKey(key))
            }
        }
    }

    fn session_key(&self, salt: [u8; SALT_BYTES]) -> Result<Zeroizing<[u8; 32]>, CodecError> {
        let mut derived = self.derived.lock().map_err(|_| CodecError::KeyDerivation)?;
        if let Some((_, key)) = derived.iter().find(|(known, _)| *known == salt) {
            return Ok(key.clone());
        }
        let key = argon2id(&self.passphrase, &salt)?;
        #[cfg(test)]
        self.derivations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if derived.len() >= MAX_RETAINED_KEYS {
            derived.remove(0);
        }
        derived.push((salt, key.clone()));
        Ok(key)
    }
}

/// RFC 9106, section 4, second recommendation. The file does not supply any
/// work factors; only a known marker can select this KDF.
fn argon2id(passphrase: &[u8], salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, CodecError> {
    let mut key = Zeroizing::new([0; 32]);
    let params =
        Params::new(64 * 1024, 3, 4, Some(key.len())).map_err(|_| CodecError::KeyDerivation)?;
    let mut memory = Zeroizing::new(Vec::new());
    memory
        .try_reserve_exact(params.block_count())
        .map_err(|_| CodecError::KeyDerivation)?;
    memory.resize(params.block_count(), Block::default());
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(passphrase, salt, key.as_mut(), memory.as_mut_slice())
        .map_err(|_| CodecError::KeyDerivation)?;
    Ok(key)
}
