//! Port through which a transcript-only controller opens and lists
//! passphrase-encrypted transcripts. The composition root implements it and
//! holds the passphrase; the controller receives no key material.

use otto_core::session::ListResult;

use crate::runtime::builder::SharedSession;

/// `resume_session` error for an encrypted path in a process started without
/// a passphrase. Startup reports the same text for `--resume`.
pub const ENCRYPTED_RESUME_REQUIRES_KEY: &str =
    "encrypted transcript resume requires OTTO_TRANSCRIPT_KEY";

/// `resume_session` error for a path without the encrypted suffix in a
/// transcript-only process: such a process never opens a plaintext session.
pub const ENCRYPTED_RESUME_TARGET: &str =
    "an encrypted session can resume only another .jsonl.ottoenc transcript";

/// The resumed transcript was created for another provider, profile or model.
pub const ENCRYPTED_RUNTIME_MISMATCH: &str =
    "encrypted transcript requires its original provider and model configuration";

pub(crate) const ENCRYPTED_SESSION_MANAGEMENT_UNAVAILABLE: &str =
    "session management is unavailable for encrypted transcripts";

/// Whether `path` names a passphrase-encrypted transcript, by its file suffix.
pub fn is_encrypted_transcript(path: &str) -> bool {
    path.ends_with(otto_session::PASSPHRASE_TRANSCRIPT_SUFFIX)
}

/// Opens and lists the current workspace's encrypted transcripts with the
/// passphrase the process was started with.
pub trait EncryptedTranscripts: Send + Sync {
    /// Opens the transcript at `reference` for appending. Derives the key, so
    /// it blocks; call it off the async workers. Fails on a wrong passphrase,
    /// a file outside the workspace session directory, or an active writer.
    fn open(&self, reference: &str) -> Result<SharedSession, String>;

    /// The workspace's encrypted transcripts, newest first, at most `limit`.
    /// Rows carry only `path`, `id` and `modified`; nothing is decrypted.
    fn list(&self, limit: usize) -> Result<ListResult, String>;
}
