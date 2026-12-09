//! Controller rules for passphrase-encrypted transcripts. The session
//! repository the composition root installs holds the passphrase and
//! performs every transcript operation; the controller receives no key
//! material and only routes paths by their suffix.

/// `resume_session` error for an encrypted path in a process started without
/// a passphrase. Startup reports the same text for `--resume`.
pub const ENCRYPTED_RESUME_REQUIRES_KEY: &str =
    "encrypted transcript resume requires OTTO_TRANSCRIPT_KEY";

/// `resume_session` error for a path without the encrypted suffix in an
/// encrypted-transcript process: such a process never opens a plaintext session.
pub const ENCRYPTED_RESUME_TARGET: &str =
    "an encrypted session can resume only another .jsonl.ottoenc transcript";

/// A fork writes a new transcript from another one; encrypted transcripts
/// have no fork implementation yet.
pub(crate) const ENCRYPTED_FORK_UNAVAILABLE: &str = "fork is unavailable for encrypted transcripts";

/// Whether `path` names a passphrase-encrypted transcript, by its file suffix.
pub fn is_encrypted_transcript(path: &str) -> bool {
    path.ends_with(otto_session::PASSPHRASE_TRANSCRIPT_SUFFIX)
}
