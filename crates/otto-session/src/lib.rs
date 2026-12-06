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
pub use expiry::{ExpiryReport, expire_session_families};
mod fork;
pub(crate) mod fsops;
pub mod lease;
mod legacy;
mod list;
mod list_for_delete;
pub mod origin;
mod permanent_delete;
mod posix_repository;
pub(crate) mod prepared;
pub mod recall;
mod repository;
pub(crate) mod store;
pub mod workspace;

#[cfg(test)]
mod tests;

pub use fork::Forked;
pub use fsops::workspace_key;
pub use legacy::archive;
pub use list::{MAX_LIST_SESSIONS, inspect, list, session_directory};
pub use posix_repository::PosixSessionRepository;
pub use prepared::ArchiveResult;
pub use prepared::Prepared;
pub use repository::WriterOwnership;
pub use repository::{DeleteCandidate, PreparedSession, SessionHandle, SessionRepository};
pub use store::UnansweredCall;
pub use store::unanswered_calls_from;
pub use store::{Recovery, RecoveryCause, Store};

/// A session id is 32 lowercase hexadecimal characters. Checked before an id
/// from a client becomes `<session directory>/<id>.jsonl`, so it cannot name
/// another path.
pub fn is_session_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
