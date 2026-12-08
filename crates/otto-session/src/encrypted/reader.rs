use std::fmt;

use chacha20poly1305::{Tag, XNonce, aead::AeadInPlace};
use zeroize::Zeroizing;

use super::{
    CodecError, Context, MAX_CONTAINER_BYTES, MAX_RECORD_BYTES, MAX_RECORDS, PlaintextRecord,
    SessionKey, TAG_BYTES, Writer, WriterKey, WriterState,
    framing::{
        FRAME_BYTES, FilePrefix, LENGTH, NONCE, PREVIOUS_TAG, SEQUENCE, aad, frame_prefix,
        header_plaintext,
    },
};

/// Only complete verification can yield an appendable writer. Tail recovery
/// requires explicit policy outside the codec, a NEW session and a NEW key.
#[derive(Debug)]
pub enum Verification<'key> {
    Complete(VerifiedContainer<'key>),
    /// Framing runs past EOF. Only the preceding prefix was verified;
    /// intact records may remain in the unverified suffix.
    IncompleteTail(VerifiedPrefix),
}

pub struct VerifiedContainer<'key> {
    writer: Writer<'key>,
    records: Vec<PlaintextRecord>,
}

impl<'key> VerifiedContainer<'key> {
    pub fn records(&self) -> &[PlaintextRecord] {
        &self.records
    }

    pub fn into_writer(self) -> Writer<'key> {
        self.writer
    }

    /// Move authenticated history and verified append state without copying.
    pub fn into_parts(self) -> (Writer<'key>, Vec<PlaintextRecord>) {
        (self.writer, self.records)
    }
}

/// An authenticated header and prefix, NEVER an append/replay permission.
/// The original bytes must be preserved; the codec never truncates them.
pub struct VerifiedPrefix {
    records: Vec<PlaintextRecord>,
    verified_bytes: usize,
}

impl VerifiedPrefix {
    pub fn records(&self) -> &[PlaintextRecord] {
        &self.records
    }

    pub fn verified_bytes(&self) -> usize {
        self.verified_bytes
    }

    pub fn into_records(self) -> Vec<PlaintextRecord> {
        self.records
    }
}

impl fmt::Debug for VerifiedContainer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VerifiedContainer([REDACTED])")
    }
}

impl fmt::Debug for VerifiedPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VerifiedPrefix([REDACTED])")
    }
}

/// A complete verification authenticates every frame. A tag mismatch at a
/// fully available declared frame returns an error and releases no records.
/// After a verified header, EOF inside a plausible frame returns only the
/// verified prefix. Its unverified length might belong to a corrupted
/// non-final frame: later intact records can remain unread. This is not proof
/// of a torn last write. A missing or partial header cannot establish identity.
///
/// This cannot detect rollback to a valid whole-frame prefix. It does not
/// deserialize Pi records, authorize reading, repair bytes or replay tools.
pub fn verify<'key>(
    key: &'key SessionKey,
    expected: &Context,
    input: &[u8],
) -> Result<Verification<'key>, CodecError> {
    verify_with_key(
        WriterKey::Borrowed(key),
        FilePrefix::RawKey,
        expected,
        input,
    )
}

pub(super) fn verify_with_key<'key>(
    key: WriterKey<'key>,
    file_prefix: FilePrefix,
    expected: &Context,
    input: &[u8],
) -> Result<Verification<'key>, CodecError> {
    if input.len() > MAX_CONTAINER_BYTES {
        return Err(CodecError::LimitExceeded);
    }
    let associated_prefix = file_prefix.as_bytes();
    if !input.starts_with(associated_prefix) {
        return Err(CodecError::Invalid);
    }
    let mut offset = associated_prefix.len();
    let mut state = WriterState::AwaitingHeader;
    let mut records = Vec::new();
    while offset < input.len() {
        if state.chain().next_sequence > MAX_RECORDS {
            return Err(CodecError::LimitExceeded);
        }
        let header = matches!(state, WriterState::AwaitingHeader);
        let remaining = &input[offset..];
        let prefix = &remaining[..remaining.len().min(FRAME_BYTES)];
        validate_prefix(expected, state, prefix)?;
        if prefix.len() < FRAME_BYTES {
            return incomplete(state, records);
        }
        let length = u32::from_be_bytes(prefix[LENGTH].try_into().map_err(|_| CodecError::Invalid)?)
            as usize;
        let frame_length = FRAME_BYTES + length + TAG_BYTES;
        if offset + frame_length > MAX_CONTAINER_BYTES {
            return Err(CodecError::LimitExceeded);
        }
        if remaining.len() < frame_length {
            return incomplete(state, records);
        }
        // Length is capped and all slicing is checked before allocating. AEAD
        // verifies the tag before decrypting; Zeroizing also erases on failure.
        let mut plaintext = Zeroizing::new(remaining[FRAME_BYTES..FRAME_BYTES + length].to_vec());
        let tag = &remaining[FRAME_BYTES + length..frame_length];
        key.as_key()
            .cipher()?
            .decrypt_in_place_detached(
                XNonce::from_slice(&prefix[NONCE]),
                &aad(associated_prefix, expected, prefix),
                &mut plaintext,
                Tag::from_slice(tag),
            )
            .map_err(|_| CodecError::Invalid)?;
        if header {
            let canonical = Zeroizing::new(header_plaintext(expected));
            if plaintext.as_slice() != canonical.as_slice() {
                return Err(CodecError::Invalid);
            }
        } else {
            records.push(PlaintextRecord(plaintext));
        }
        offset += frame_length;
        state = state.advance(tag.try_into().map_err(|_| CodecError::Invalid)?, offset);
    }
    if matches!(state, WriterState::AwaitingHeader) {
        return Err(CodecError::Invalid);
    }
    Ok(Verification::Complete(VerifiedContainer {
        writer: Writer {
            key,
            file_prefix,
            context: expected.clone(),
            state,
        },
        records,
    }))
}

fn incomplete<'key>(
    state: WriterState,
    records: Vec<PlaintextRecord>,
) -> Result<Verification<'key>, CodecError> {
    let WriterState::Appending(chain) = state else {
        return Err(CodecError::Invalid);
    };
    Ok(Verification::IncompleteTail(VerifiedPrefix {
        records,
        verified_bytes: chain.bytes,
    }))
}

/// Check known structural bytes EVEN for a partial prefix. A damaged sequence,
/// reserved byte, purpose or previous tag is invalid, never a benign tail.
fn validate_prefix(context: &Context, state: WriterState, prefix: &[u8]) -> Result<(), CodecError> {
    let header = matches!(state, WriterState::AwaitingHeader);
    let expected = frame_prefix(state.kind(), context, state.chain(), 0, [0; 24]);
    for range in [0..4, SEQUENCE, PREVIOUS_TAG] {
        for i in range {
            if let Some(byte) = prefix.get(i)
                && *byte != expected[i]
            {
                return Err(CodecError::Invalid);
            }
        }
    }
    if prefix.len() >= LENGTH.end {
        let length = u32::from_be_bytes(prefix[LENGTH].try_into().map_err(|_| CodecError::Invalid)?)
            as usize;
        if length > MAX_RECORD_BYTES {
            return Err(CodecError::LimitExceeded);
        }
        if header && length != header_plaintext(context).len() {
            return Err(CodecError::Invalid);
        }
    }
    Ok(())
}
