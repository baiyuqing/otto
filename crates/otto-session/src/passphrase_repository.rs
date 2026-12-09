//! The session repository over passphrase-encrypted transcripts:
//! [`PassphraseSessionRepository`].
//!
//! It serves one workspace and holds the process passphrase until it is
//! dropped. Transcripts are `<session directory>/<id>.jsonl.ottoenc`; a
//! plaintext `<id>.jsonl` is neither listed nor opened. Listing reads only
//! file names and the container marker; opening, archiving, deleting and
//! reading custom data derive the file's key from the passphrase.
//! Sub-agent transcripts and forks are not implemented for this format.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use otto_core::session::{ForkError, ForkPoint, Header, ListResult, PiError, SessionInfo, Warning};
use zeroize::Zeroizing;

use crate::store::{INTERRUPTED_TRANSCRIPT, read_passphrase_entries, scan_passphrase_transcripts};
#[cfg(test)]
mod tests;

use crate::{
    ArchiveResult, DeleteCandidate, Forked, PASSPHRASE_TRANSCRIPT_SUFFIX, PreparedSession,
    SessionHandle, SessionRepository, Store, WriterOwnership,
};

/// `create_child_lazy` error: sub-agent transcripts have no encrypted form yet.
pub const CHILD_TRANSCRIPTS_UNAVAILABLE: &str =
    "sub-agent transcripts are unavailable for encrypted transcripts";

/// `fork`, `fork_points` and `fork_context` error.
pub const FORK_UNAVAILABLE: &str = "fork is unavailable for encrypted transcripts";

/// The error for every open failure other than an interrupted transcript.
/// It does not say which check failed, so a caller learns nothing about the
/// passphrase from it.
pub const OPEN_FAILED: &str = "cannot open encrypted transcript: incorrect passphrase, invalid transcript, or writer already active";

/// Passphrase-encrypted transcripts of one workspace.
pub struct PassphraseSessionRepository {
    workspace: String,
    workspace_id: String,
    passphrase: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for PassphraseSessionRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PassphraseSessionRepository([REDACTED])")
    }
}

impl PassphraseSessionRepository {
    /// The repository of the canonical `workspace`, whose stable identity
    /// must already exist: each transcript is bound to that identity.
    pub fn new(workspace: &str, passphrase: Zeroizing<Vec<u8>>) -> Result<Self, PiError> {
        if passphrase.is_empty() {
            return Err(PiError::invalid("transcript passphrase must not be empty"));
        }
        let identity = crate::workspace::read(Path::new(workspace))?.ok_or_else(|| {
            PiError::other("cannot resolve encrypted transcript workspace identity")
        })?;
        Ok(Self {
            workspace: workspace.to_owned(),
            workspace_id: identity.id,
            passphrase,
        })
    }

    fn check_workspace(&self, workspace: &str) -> Result<(), PiError> {
        if workspace != self.workspace {
            return Err(PiError::invalid(
                "encrypted transcripts are available only for the process workspace",
            ));
        }
        Ok(())
    }

    /// Opens and locks `<directory>/<id>.jsonl.ottoenc` and checks that its
    /// recorded workspace is this one.
    fn open(&self, directory: &Path, id: &str) -> Result<Store, PiError> {
        let store =
            Store::open_passphrase_transcript(directory, id, &self.workspace_id, &self.passphrase)
                .map_err(|error| {
                    if error.to_string().contains(INTERRUPTED_TRANSCRIPT) {
                        error
                    } else {
                        PiError::other(OPEN_FAILED)
                    }
                })?;
        match crate::workspace::owns_session(&self.workspace, &store.header().workspace) {
            Ok(true) => Ok(store),
            _ => {
                let _ = store.close();
                Err(PiError::invalid(
                    "encrypted transcript belongs to another workspace",
                ))
            }
        }
    }

    /// Opens a transcript only at `<root>/<workspace key>/` or its `archive/`.
    fn open_listed(&self, root: &Path, workspace: &str, reference: &str) -> Result<Store, PiError> {
        self.check_workspace(workspace)?;
        let (_, _, _, candidate) = crate::prepared::validate_listed_candidate_path(
            root,
            workspace,
            Path::new(reference),
            PASSPHRASE_TRANSCRIPT_SUFFIX,
        )?;
        let (directory, id) = locate(&candidate)?;
        self.open(&directory, &id)
    }

    fn custom_data_at(&self, directory: &Path, id: &str, custom_type: &str) -> Option<String> {
        let entries =
            read_passphrase_entries(directory, id, &self.workspace_id, &self.passphrase).ok()?;
        let (index, _) = otto_core::session::context::index_context_entries(&entries).ok()?;
        let leaf = entries.last().map_or("", |entry| entry.id.as_str());
        let path = otto_core::session::context::active_context_path(&entries, leaf, &index).ok()?;
        path.iter().rev().find_map(|entry| {
            let custom = entry.custom.as_ref()?;
            (custom.custom_type == custom_type)
                .then(|| custom.data.as_ref().map(|data| data.get().to_owned()))
                .flatten()
        })
    }

    fn candidates(directory: &Path, archived: bool) -> Result<Vec<DeleteCandidate>, PiError> {
        let (found, skipped) = scan_passphrase_transcripts(directory)?;
        if skipped > 0 {
            return Err(PiError::other(
                "an encrypted transcript candidate could not be read",
            ));
        }
        Ok(found
            .into_iter()
            .map(|(id, _)| DeleteCandidate {
                path: directory
                    .join(format!("{id}{PASSPHRASE_TRANSCRIPT_SUFFIX}"))
                    .to_string_lossy()
                    .into_owned(),
                id,
                // A name is inside the encrypted records; listing derives no key.
                name: String::new(),
                archived,
            })
            .collect())
    }
}

/// The directory and session ID of `<directory>/<id>.jsonl.ottoenc`; a
/// relative reference is resolved against the working directory.
fn locate(reference: &str) -> Result<(PathBuf, String), PiError> {
    let path = Path::new(reference);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| PiError::other(format!("resolve transcript path: {error}")))?
            .join(path)
    };
    let id = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(PASSPHRASE_TRANSCRIPT_SUFFIX))
        .filter(|id| crate::is_session_id(id))
        .ok_or_else(|| PiError::invalid("not an encrypted transcript path"))?
        .to_owned();
    let directory = path
        .parent()
        .ok_or_else(|| PiError::invalid("encrypted transcript has no directory"))?
        .to_path_buf();
    Ok((directory, id))
}

impl SessionRepository for PassphraseSessionRepository {
    fn custom_data(&self, reference: &str, custom_type: &str) -> Option<String> {
        let (directory, id) = locate(reference).ok()?;
        self.custom_data_at(&directory, &id, custom_type)
    }

    fn custom_data_for(
        &self,
        root: &Path,
        workspace: &str,
        session_id: &str,
        custom_type: &str,
    ) -> Option<String> {
        if !crate::is_session_id(session_id) || self.check_workspace(workspace).is_err() {
            return None;
        }
        let directory = crate::session_directory(root, workspace).ok()?;
        self.custom_data_at(&directory, session_id, custom_type)
    }

    fn create_lazy(
        &self,
        root: &Path,
        header: Header,
        _failover_seconds: Option<u64>,
    ) -> Result<Arc<dyn SessionHandle>, String> {
        self.check_workspace(&header.workspace)
            .map_err(|error| error.to_string())?;
        let store = Store::create_passphrase_lazy(
            root,
            header,
            &self.workspace_id,
            self.passphrase.clone(),
        )
        .map_err(|error| error.to_string())?;
        Ok(Arc::new(store))
    }

    fn create_child_lazy(
        &self,
        _parent_reference: &str,
        _name: &str,
        _header: Header,
        _parent_writer: Option<Arc<dyn WriterOwnership>>,
    ) -> Result<(Arc<dyn SessionHandle>, String), String> {
        Err(CHILD_TRANSCRIPTS_UNAVAILABLE.to_owned())
    }

    fn prepare(
        &self,
        reference: &str,
        _create_lease: Option<u64>,
    ) -> Result<Box<dyn PreparedSession>, String> {
        let (directory, id) = locate(reference).map_err(|error| error.to_string())?;
        let store = self
            .open(&directory, &id)
            .map_err(|error| error.to_string())?;
        Ok(Box::new(PassphrasePrepared::new(store)))
    }

    fn prepare_listed(
        &self,
        root: &Path,
        workspace: &str,
        reference: &str,
        _create_lease: Option<u64>,
    ) -> Result<Box<dyn PreparedSession>, PiError> {
        let store = self.open_listed(root, workspace, reference)?;
        Ok(Box::new(PassphrasePrepared::new(store)))
    }

    fn list(
        &self,
        root: &Path,
        workspace: &str,
        current_reference: &str,
        limit: usize,
    ) -> Result<ListResult, String> {
        self.check_workspace(workspace)
            .map_err(|error| error.to_string())?;
        let directory =
            crate::session_directory(root, workspace).map_err(|error| error.to_string())?;
        let mut result = crate::list_passphrase_transcripts(&directory, limit)
            .map_err(|error| error.to_string())?;
        for row in &mut result.sessions {
            row.current = !current_reference.is_empty() && row.path == current_reference;
        }
        Ok(result)
    }

    fn list_for_delete(
        &self,
        root: &Path,
        workspace: &str,
    ) -> Result<Vec<DeleteCandidate>, String> {
        self.check_workspace(workspace)
            .map_err(|error| error.to_string())?;
        let directory =
            crate::session_directory(root, workspace).map_err(|error| error.to_string())?;
        let mut candidates =
            Self::candidates(&directory, false).map_err(|error| error.to_string())?;
        candidates.extend(
            Self::candidates(&directory.join("archive"), true)
                .map_err(|error| error.to_string())?,
        );
        Ok(candidates)
    }

    fn archive(
        &self,
        root: &Path,
        workspace: &str,
        reference: &str,
    ) -> Result<ArchiveResult, PiError> {
        let store = self.open_listed(root, workspace, reference)?;
        let result = store.archive(root, workspace);
        let closed = store.close();
        let result = result?;
        closed?;
        Ok(result)
    }

    fn permanent_delete(
        &self,
        root: &Path,
        workspace: &str,
        reference: &str,
    ) -> Result<(), PiError> {
        let store = self.open_listed(root, workspace, reference)?;
        let result = store.delete_permanently(root, workspace);
        if result.is_err() {
            let _ = store.close();
        }
        result
    }

    fn fork(
        &self,
        _reference: &str,
        _before: Option<&str>,
        _new_id: &str,
        _request_id: Option<&str>,
    ) -> Result<Forked, ForkError> {
        Err(ForkError::Session(PiError::other(FORK_UNAVAILABLE)))
    }

    fn fork_points(&self, _reference: &str) -> Result<Vec<ForkPoint>, String> {
        Err(FORK_UNAVAILABLE.to_owned())
    }

    fn fork_context(
        &self,
        _reference: &str,
        _prompt: &str,
    ) -> Result<Vec<otto_core::model::Message>, String> {
        Err(FORK_UNAVAILABLE.to_owned())
    }
}

/// An opened, locked passphrase transcript awaiting activation. Opening
/// already verified every record, so activation does no further I/O.
struct PassphrasePrepared {
    store: Store,
    info: SessionInfo,
}

impl PassphrasePrepared {
    fn new(store: Store) -> Self {
        let header = store.header();
        let info = SessionInfo {
            path: store.path(),
            id: header.id,
            cwd: header.workspace,
            name: store.name(),
            created: header.created_at,
            message_count: store.messages().len() as i64,
            profile: header.profile,
            provider: header.provider,
            model: header.model,
            ..SessionInfo::default()
        };
        Self { store, info }
    }
}

impl PreparedSession for PassphrasePrepared {
    fn info(&self) -> SessionInfo {
        self.info.clone()
    }

    fn with_replayable(self: Box<Self>, _replayable: fn(&str) -> bool) -> Box<dyn PreparedSession> {
        // An interrupted transcript is refused on open, so nothing replays.
        self
    }

    fn activate(self: Box<Self>) -> Result<(Arc<dyn SessionHandle>, Vec<Warning>), String> {
        Ok((Arc::new(self.store), Vec::new()))
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        self.store.close().map_err(|error| error.to_string())
    }
}
