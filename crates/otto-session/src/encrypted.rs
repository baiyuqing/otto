//! Independently testable **draft**, not a production storage format.
//!
//! No normal store/frontend enables this feature. Signed-Mac authorization,
//! content-egress review and production-format review remain separate gates.
//! Callers supply already-redacted logical records and independently trusted
//! attribution. The codec neither authorizes access nor performs file I/O.
//! The nested [`journal`] is a separate pinned-filesystem I/O adapter; neither
//! the codec nor that adapter is selected by any production frontend.
//! `IncompleteTail` means the next declared frame exceeds the available input,
//! not necessarily that the last write was torn: a damaged length can hide
//! later intact records. Its verified prefix carries the writer that appends
//! after it; a caller that appends must first save and remove the unverified
//! suffix, as `journal::TornJournal` does. Errors return no plaintext; the
//! codec never changes input bytes and never runs a tool.

use std::fmt;

use chacha20poly1305::{XChaCha20Poly1305, XNonce, aead::AeadInPlace, aead::KeyInit};
use zeroize::{Zeroize, Zeroizing};

mod framing;
pub mod journal;
mod passphrase;
mod reader;
#[cfg(test)]
mod tests;

pub use reader::{Verification, VerifiedContainer, VerifiedPrefix, verify};

pub use passphrase::PassphraseKeys;
pub(crate) use passphrase::{PASSPHRASE_MARKER_BYTES, has_passphrase_marker};

use framing::{FRAME_BYTES, FilePrefix, FrameKind, aad, frame_prefix, header_plaintext};

/// Draft limits, not a frozen production wire contract. They equal the
/// plaintext transcript limits, so an encrypted transcript holds what a
/// plaintext one can. The record count is bounded only by the container size.
pub const MAX_RECORD_BYTES: usize = otto_core::session::MAX_SESSION_ENTRY_BYTES;
pub const MAX_CONTAINER_BYTES: usize = otto_core::session::MAX_SESSION_FILE_BYTES;
pub const MAX_WORKSPACE_BYTES: usize = 256;
const TAG_BYTES: usize = 16;
const NONCE_BYTES: usize = 24;

/// Stable, non-sensitive error classes; never include keys, bodies or paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodecError {
    #[error("encrypted draft key must contain exactly 32 bytes")]
    InvalidKey,
    #[error("encrypted draft attribution is invalid")]
    InvalidContext,
    #[error("encrypted draft input exceeds a bounded limit")]
    LimitExceeded,
    #[error("encrypted draft input is invalid or unauthenticated")]
    Invalid,
    #[error("encrypted draft writer is in the wrong state")]
    InvalidState,
    #[error("operating-system secure randomness is unavailable")]
    RandomUnavailable,
    #[error("encrypted draft passphrase must contain 1 to 1024 bytes")]
    InvalidPassphrase,
    #[error("encrypted draft passphrase key derivation is unavailable")]
    KeyDerivation,
}

/// Owns only a 256-bit key. No serialization, cloning or key-revealing Debug.
///
/// Owned key bytes and the RustCrypto cipher's key are zeroized on drop. This
/// is best effort: it cannot erase caller copies, registers, swap or snapshots.
pub struct SessionKey(Zeroizing<[u8; 32]>);

impl SessionKey {
    /// Import from an authorized backend; the caller owns erasure of its copy.
    pub fn from_slice(bytes: &[u8]) -> Result<Self, CodecError> {
        let mut key = Zeroizing::new([0; 32]);
        if bytes.len() != key.len() {
            return Err(CodecError::InvalidKey);
        }
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    pub fn generate() -> Result<Self, CodecError> {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(key.as_mut()).map_err(|_| CodecError::RandomUnavailable)?;
        Ok(Self(key))
    }

    fn cipher(&self) -> Result<XChaCha20Poly1305, CodecError> {
        XChaCha20Poly1305::new_from_slice(self.0.as_ref()).map_err(|_| CodecError::InvalidKey)
    }
}

impl fmt::Debug for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionKey([REDACTED])")
    }
}

/// Disjoint AEAD domains for the transcript and metadata streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum StreamPurpose {
    Transcript = 1,
    Metadata = 2,
}

/// Attribution must come from the selected session/workspace, NOT the file.
#[derive(Clone, PartialEq, Eq)]
pub struct Context {
    session_id: String,
    workspace_id: String,
    purpose: StreamPurpose,
}

impl Context {
    pub fn new(
        session_id: &str,
        workspace_id: &str,
        purpose: StreamPurpose,
    ) -> Result<Self, CodecError> {
        if !crate::is_session_id(session_id)
            || workspace_id.is_empty()
            || workspace_id.len() > MAX_WORKSPACE_BYTES
            || !workspace_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
        {
            return Err(CodecError::InvalidContext);
        }
        Ok(Self {
            session_id: session_id.to_owned(),
            workspace_id: workspace_id.to_owned(),
            purpose,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    pub fn purpose(&self) -> StreamPurpose {
        self.purpose
    }
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Context([REDACTED attribution])")
    }
}

/// Authenticated bytes only. No Debug/Display/serde disclosure; erases its
/// owned allocation on drop. Callers must also protect copies they create.
pub struct PlaintextRecord(Zeroizing<Vec<u8>>);

impl PlaintextRecord {
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl fmt::Debug for PlaintextRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlaintextRecord([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChainState {
    next_sequence: u64,
    previous_tag: [u8; TAG_BYTES],
    bytes: usize,
}

impl ChainState {
    const EMPTY: Self = Self {
        next_sequence: 0,
        previous_tag: [0; TAG_BYTES],
        bytes: 0,
    };
}

/// The initial chain values are framing data, not a phase sentinel. Only a
/// committed/authenticated header grants permission to append records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriterState {
    AwaitingHeader,
    Appending(ChainState),
}

impl WriterState {
    fn chain(self) -> ChainState {
        match self {
            Self::AwaitingHeader => ChainState::EMPTY,
            Self::Appending(chain) => chain,
        }
    }

    fn kind(self) -> FrameKind {
        match self {
            Self::AwaitingHeader => FrameKind::Header,
            Self::Appending(_) => FrameKind::Record,
        }
    }

    /// The same transition is used by committed writes and authenticated reads.
    fn advance(self, tag: [u8; TAG_BYTES], end: usize) -> Self {
        let chain = self.chain();
        Self::Appending(ChainState {
            next_sequence: chain.next_sequence + 1,
            previous_tag: tag,
            bytes: end,
        })
    }
}

/// A single-writer in-memory state machine. Creation writes nothing. State
/// advances only when a prepared frame is explicitly committed after durable
/// I/O; do not reuse a writer after an uncertain I/O outcome. Nonce generation
/// is independent of this state, including abandoned writes/crash retries.
pub struct Writer<'key> {
    key: WriterKey<'key>,
    file_prefix: FilePrefix,
    context: Context,
    state: WriterState,
}

impl<'key> Writer<'key> {
    pub fn new(key: &'key SessionKey, context: Context) -> Self {
        Self::with_key(WriterKey::Borrowed(key), FilePrefix::RawKey, context)
    }

    fn with_key(key: WriterKey<'key>, file_prefix: FilePrefix, context: Context) -> Self {
        Self {
            key,
            file_prefix,
            context,
            state: WriterState::AwaitingHeader,
        }
    }

    pub fn context(&self) -> &Context {
        &self.context
    }

    /// Includes the header bytes after its commit.
    pub fn committed_bytes(&self) -> usize {
        self.state.chain().bytes
    }

    pub fn committed_records(&self) -> u64 {
        match self.state {
            WriterState::AwaitingHeader => 0,
            WriterState::Appending(chain) => chain.next_sequence - 1,
        }
    }

    /// Includes the draft container prefix. Commit only after confirmed durable
    /// publication; dropping this value abandons preparation without mutation.
    pub fn prepare_header(&mut self) -> Result<PendingRecord<'_, 'key>, CodecError> {
        if !matches!(self.state, WriterState::AwaitingHeader) {
            return Err(CodecError::InvalidState);
        }
        let plaintext = Zeroizing::new(header_plaintext(&self.context));
        self.prepare(&plaintext)
    }

    pub fn prepare_record(
        &mut self,
        plaintext: &[u8],
    ) -> Result<PendingRecord<'_, 'key>, CodecError> {
        if !matches!(self.state, WriterState::Appending(_)) {
            return Err(CodecError::InvalidState);
        }
        self.prepare(plaintext)
    }

    fn prepare(&mut self, plaintext: &[u8]) -> Result<PendingRecord<'_, 'key>, CodecError> {
        self.prepare_with_nonce(plaintext, os_nonce)
    }

    fn prepare_with_nonce(
        &mut self,
        plaintext: &[u8],
        nonce_source: fn() -> Result<[u8; NONCE_BYTES], CodecError>,
    ) -> Result<PendingRecord<'_, 'key>, CodecError> {
        let state = self.state;
        let chain = state.chain();
        let kind = state.kind();
        if plaintext.len() > MAX_RECORD_BYTES {
            return Err(CodecError::LimitExceeded);
        }
        let file_prefix = self.file_prefix.as_bytes();
        let initial_prefix = if matches!(state, WriterState::AwaitingHeader) {
            file_prefix
        } else {
            &[]
        };
        let prefix_len = initial_prefix.len();
        let bytes = self
            .committed_bytes()
            .checked_add(prefix_len + FRAME_BYTES + TAG_BYTES + plaintext.len())
            .filter(|&len| len <= MAX_CONTAINER_BYTES)
            .ok_or(CodecError::LimitExceeded)?;
        let nonce = nonce_source()?;
        let prefix = frame_prefix(kind, &self.context, chain, plaintext.len(), nonce);
        let associated = aad(file_prefix, &self.context, &prefix);
        let mut ciphertext = Zeroizing::new(plaintext.to_vec());
        let tag = self
            .key
            .as_key()
            .cipher()?
            .encrypt_in_place_detached(XNonce::from_slice(&nonce), &associated, &mut ciphertext)
            .map_err(|_| CodecError::Invalid)?;
        let mut encoded =
            Vec::with_capacity(prefix_len + FRAME_BYTES + plaintext.len() + TAG_BYTES);
        encoded.extend_from_slice(initial_prefix);
        encoded.extend_from_slice(&prefix);
        encoded.extend_from_slice(&ciphertext);
        encoded.extend_from_slice(&tag);
        let next = state.advance(tag.into(), bytes);
        ciphertext.zeroize();
        Ok(PendingRecord {
            writer: self,
            encoded,
            next,
        })
    }
}

enum WriterKey<'key> {
    Borrowed(&'key SessionKey),
    Derived(SessionKey),
}

impl WriterKey<'_> {
    fn as_key(&self) -> &SessionKey {
        match self {
            Self::Borrowed(key) => key,
            Self::Derived(key) => key,
        }
    }
}

fn os_nonce() -> Result<[u8; NONCE_BYTES], CodecError> {
    let mut nonce = [0; NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| CodecError::RandomUnavailable)?;
    Ok(nonce)
}

impl fmt::Debug for Writer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Writer([REDACTED])")
    }
}

/// Unique borrow prevents preparing/committing competing frames. Only encoded
/// ciphertext is exposed. This is not an I/O transaction or a durability claim.
#[must_use = "commit only after confirmed durable I/O; drop to abandon"]
pub struct PendingRecord<'writer, 'key> {
    writer: &'writer mut Writer<'key>,
    encoded: Vec<u8>,
    next: WriterState,
}

impl PendingRecord<'_, '_> {
    pub fn as_bytes(&self) -> &[u8] {
        &self.encoded
    }

    pub fn commit(self) {
        self.writer.state = self.next;
    }
}

impl fmt::Debug for PendingRecord<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PendingRecord([ciphertext])")
    }
}
