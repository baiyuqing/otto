//! Native session store: the `SessionRepository` contracts, the JSONL
//! journal [`Store`] with its listing, fork, archive and delete operations,
//! the writer lease in [`lease`], the per-turn event log in [`event_log`] and
//! the workspace identity in [`workspace`].
//! The journal files are read and written through the `fsops::files`
//! contract.

// Developer-only codec. No normal store or frontend routes into this draft.
#[cfg(feature = "draft-encrypted-sessions")]
#[doc(hidden)]
pub mod encrypted;
pub mod event_log;
mod expiry;
pub mod failover;
pub use expiry::{ExpiryReport, expire_session_families};
mod fork;
pub(crate) mod fsops;
pub mod lease;
mod legacy;
mod list;
mod list_for_delete;
pub mod origin;
#[cfg(feature = "draft-encrypted-sessions")]
mod passphrase_repository;
mod permanent_delete;
mod posix_repository;
pub(crate) mod prepared;
mod random;
pub mod recall;
mod repository;
pub(crate) mod store;
pub mod workspace;
pub mod workspace_path;

#[cfg(test)]
mod tests;

pub use fork::Forked;
pub use fsops::workspace_key;
pub use legacy::archive;
pub use list::{MAX_LIST_SESSIONS, inspect, list, session_directory};
#[cfg(feature = "draft-encrypted-sessions")]
pub use passphrase_repository::{OPEN_FAILED, PassphraseSessionRepository};
pub use posix_repository::PosixSessionRepository;
pub use prepared::ArchiveResult;
pub use prepared::Prepared;
pub use repository::WriterOwnership;
pub use repository::{DeleteCandidate, PreparedSession, SessionHandle, SessionRepository};
pub use store::UnansweredCall;
#[cfg(feature = "draft-encrypted-sessions")]
pub use store::list_passphrase_transcripts;
pub use store::unanswered_calls_from;
pub use store::{Recovery, RecoveryCause, Store};

/// File-name suffix of a passphrase-encrypted transcript, `<id>.jsonl.ottoenc`.
/// Defined without the draft feature so callers can route a path by its name.
pub const PASSPHRASE_TRANSCRIPT_SUFFIX: &str = ".jsonl.ottoenc";

/// The transcript `<stem><suffix>` whose session stem path is `stem`, such as
/// the parent transcript of the sub-agent directory `stem`.
pub fn transcript_path_for_stem(stem: &std::path::Path, suffix: &str) -> std::path::PathBuf {
    let mut path = stem.as_os_str().to_owned();
    path.push(suffix);
    std::path::PathBuf::from(path)
}

/// File-name suffix of a plaintext transcript, `<id>.jsonl`.
pub const PLAINTEXT_TRANSCRIPT_SUFFIX: &str = ".jsonl";

/// Both transcript suffixes, plaintext first.
pub const TRANSCRIPT_SUFFIXES: [&str; 2] =
    [PLAINTEXT_TRANSCRIPT_SUFFIX, PASSPHRASE_TRANSCRIPT_SUFFIX];

/// The session stem of a transcript file name: `<id>` for `<id>.jsonl` and
/// `<id>.jsonl.ottoenc`, `None` for any other name.
pub fn transcript_stem(file_name: &str) -> Option<&str> {
    file_name
        .strip_suffix(PASSPHRASE_TRANSCRIPT_SUFFIX)
        .or_else(|| file_name.strip_suffix(PLAINTEXT_TRANSCRIPT_SUFFIX))
}

/// `<directory>/<stem>` for the transcript at `transcript`: the directory of
/// its sub-agent transcripts. Both transcript suffixes share the stem, so a
/// sidecar or child directory has the same name in either mode. A path with
/// another suffix loses only its last extension, as before both suffixes
/// existed.
pub fn transcript_stem_path(transcript: &std::path::Path) -> std::path::PathBuf {
    match transcript
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(transcript_stem)
    {
        Some(stem) => transcript.with_file_name(stem),
        None => transcript.with_extension(""),
    }
}

/// `<directory>/<stem>.<extension>` for the transcript at `transcript`, such
/// as `<id>.inbox.json`. See [`transcript_stem_path`].
pub fn transcript_sidecar_path(
    transcript: &std::path::Path,
    extension: &str,
) -> std::path::PathBuf {
    let mut path = transcript_stem_path(transcript).into_os_string();
    path.push(".");
    path.push(extension);
    path.into()
}

/// A session id is 32 lowercase hexadecimal characters. Checked before an id
/// from a client becomes `<session directory>/<id>.jsonl`, so it cannot name
/// another path.
pub fn is_session_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
