//! Canonical draft framing, deliberately private and not a frozen format.
use super::{ChainState, Context, passphrase::PassphrasePrefix};

pub(super) const FILE_PREFIX: [u8; 16] = *b"OTTOENC-DRAFT\0\x01\0";
pub(super) const FRAME_BYTES: usize = 56;
pub(super) const LENGTH: std::ops::Range<usize> = 4..8;
pub(super) const SEQUENCE: std::ops::Range<usize> = 8..16;
pub(super) const PREVIOUS_TAG: std::ops::Range<usize> = 16..32;
pub(super) const NONCE: std::ops::Range<usize> = 32..56;

pub(super) enum FilePrefix {
    RawKey,
    Passphrase(PassphrasePrefix),
}

impl FilePrefix {
    pub(super) fn as_bytes(&self) -> &[u8] {
        match self {
            Self::RawKey => &FILE_PREFIX,
            Self::Passphrase(prefix) => prefix.as_bytes(),
        }
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum FrameKind {
    Header = 0,
    Record = 1,
}

pub(super) fn frame_prefix(
    kind: FrameKind,
    context: &Context,
    state: ChainState,
    length: usize,
    nonce: [u8; 24],
) -> [u8; FRAME_BYTES] {
    let mut out = [0; FRAME_BYTES];
    out[0] = kind as u8;
    out[1] = context.purpose as u8;
    // Bytes 2..4 are reserved and MUST be zero. Big endian, fixed widths,
    // no alternate encoding; length excludes nonce/header/tag, includes body.
    out[LENGTH].copy_from_slice(&(length as u32).to_be_bytes());
    out[SEQUENCE].copy_from_slice(&state.next_sequence.to_be_bytes());
    out[PREVIOUS_TAG].copy_from_slice(&state.previous_tag);
    out[NONCE].copy_from_slice(&nonce);
    out
}

pub(super) fn aad(file_prefix: &[u8], context: &Context, prefix: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(128 + file_prefix.len() + context.workspace_id.len());
    out.extend_from_slice(b"otto-session-draft-frame\0");
    out.extend_from_slice(file_prefix);
    out.extend_from_slice(context.session_id.as_bytes());
    out.push(context.purpose as u8);
    out.extend_from_slice(&(context.workspace_id.len() as u16).to_be_bytes());
    out.extend_from_slice(context.workspace_id.as_bytes());
    out.extend_from_slice(prefix);
    out
}

pub(super) fn header_plaintext(context: &Context) -> Vec<u8> {
    let mut out = Vec::with_capacity(48 + context.workspace_id.len());
    out.extend_from_slice(b"header-v1\0");
    out.extend_from_slice(context.session_id.as_bytes());
    out.push(context.purpose as u8);
    out.extend_from_slice(&(context.workspace_id.len() as u16).to_be_bytes());
    out.extend_from_slice(context.workspace_id.as_bytes());
    out
}
