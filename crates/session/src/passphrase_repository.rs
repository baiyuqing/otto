//! The session repository over passphrase-encrypted transcripts:
//! [`PassphraseSessionRepository`].
//!
//! It serves one workspace and holds the process passphrase, with the keys
//! derived from it, until it is dropped. Transcripts are
//! `<session directory>/<id>.jsonl.ottoenc`, and a session's sub-agent
//! transcripts are `<session directory>/<id>/<task>-<child id>.jsonl.ottoenc`,
//! keyed from the session's key. A plaintext `<id>.jsonl` is neither listed
//! nor opened. Resume listings decrypt previews in memory for the returned
//! rows only; delete listings read only file names and the container marker.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use otto_transcript::{
    ForkError, ForkPoint, Header, ListResult, PiError, SessionInfo, Warning, build_context,
};
use zeroize::Zeroizing;

use crate::encrypted::PassphraseKeys;
use crate::store::{
    passphrase_jsonl, read_passphrase_entries, read_passphrase_file, scan_passphrase_transcripts,
    write_passphrase_transcript,
};
#[cfg(test)]
mod tests;

use crate::{
    ArchiveResult, DeleteCandidate, Forked, PASSPHRASE_TRANSCRIPT_SUFFIX, PreparedSession,
    SessionHandle, SessionRepository, Store, WriterOwnership,
};

/// The error for every open failure. It does not say which check failed, so
/// a caller learns nothing about the passphrase from it.
pub const OPEN_FAILED: &str = "cannot open encrypted transcript: incorrect passphrase, invalid transcript, or writer already active";

/// Passphrase-encrypted transcripts of one workspace.
pub struct PassphraseSessionRepository {
    workspace: String,
    workspace_id: String,
    keys: Arc<PassphraseKeys>,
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
        let keys = PassphraseKeys::new(passphrase)
            .map_err(|_| PiError::invalid("transcript passphrase must contain 1 to 1024 bytes"))?;
        let identity = otto_workspace::identity::read(Path::new(workspace))
            .map_err(crate::fsops::workspace_error)?
            .ok_or_else(|| {
                PiError::other("cannot resolve encrypted transcript workspace identity")
            })?;
        Ok(Self {
            workspace: workspace.to_owned(),
            workspace_id: identity.id,
            keys: Arc::new(keys),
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
    /// recorded workspace is this one. The warnings report a removed final
    /// frame.
    fn open(&self, directory: &Path, id: &str) -> Result<(Store, Vec<Warning>), PiError> {
        let (store, warnings) = Store::open_passphrase_with_keys(
            directory,
            id,
            &self.workspace_id,
            &self.keys,
            &|_, _| true,
        )
        .map_err(|_| PiError::other(OPEN_FAILED))?;
        match otto_workspace::identity::owns_session(&self.workspace, &store.header().workspace) {
            Ok(true) => Ok((store, warnings)),
            _ => {
                let _ = store.close();
                Err(PiError::invalid(
                    "encrypted transcript belongs to another workspace",
                ))
            }
        }
    }

    /// Opens a transcript only at `<root>/<workspace key>/` or its `archive/`.
    fn open_listed(
        &self,
        root: &Path,
        workspace: &str,
        reference: &str,
    ) -> Result<(Store, Vec<Warning>), PiError> {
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
            read_passphrase_entries(directory, id, &self.workspace_id, &self.keys).ok()?;
        let (index, _) = otto_transcript::context::index_context_entries(&entries).ok()?;
        let leaf = entries.last().map_or("", |entry| entry.id.as_str());
        let path = otto_transcript::context::active_context_path(&entries, leaf, &index).ok()?;
        path.iter().rev().find_map(|entry| {
            let custom = entry.custom.as_ref()?;
            (custom.custom_type == custom_type)
                .then(|| custom.data.as_ref().map(|data| data.get().to_owned()))
                .flatten()
        })
    }

    /// The entries of the session transcript `reference`, read without a lock.
    fn entries(&self, reference: &str) -> Result<Vec<otto_transcript::PiEntry>, PiError> {
        let (directory, id) = locate(reference)?;
        read_passphrase_entries(&directory, &id, &self.workspace_id, &self.keys)
    }

    fn listing_preview(&self, directory: &Path, id: &str) -> Option<(String, String)> {
        let decoded = read_passphrase_file(directory, id, &self.workspace_id, &self.keys).ok()?;
        if !otto_workspace::identity::owns_session(&self.workspace, &decoded.header.cwd).ok()? {
            return None;
        }
        let leaf = decoded.entries.last().map_or("", |entry| entry.id.as_str());
        let (resolved, _) = build_context(&decoded.entries, leaf).ok()?;
        Some(crate::list::listing_preview(
            &resolved.session_name,
            &resolved.messages,
        ))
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
        let store =
            Store::create_passphrase_lazy(root, header, &self.workspace_id, Arc::clone(&self.keys))
                .map_err(|error| error.to_string())?;
        Ok(Arc::new(store))
    }

    fn create_child_lazy(
        &self,
        parent_reference: &str,
        name: &str,
        header: Header,
        parent_writer: Option<Arc<dyn WriterOwnership>>,
    ) -> Result<(Arc<dyn SessionHandle>, String), String> {
        self.check_workspace(&header.workspace)
            .map_err(|error| error.to_string())?;
        let parent = Path::new(parent_reference);
        let store = Store::create_passphrase_child_lazy(
            parent,
            name,
            header,
            &self.workspace_id,
            Arc::clone(&self.keys),
        )
        .map_err(|error| error.to_string())?;
        if let Some(parent_writer) = parent_writer {
            store.set_lease_check(parent_writer);
        }
        let reference = crate::transcript_stem_path(parent)
            .join(format!("{name}{PASSPHRASE_TRANSCRIPT_SUFFIX}"))
            .to_string_lossy()
            .into_owned();
        Ok((Arc::new(store), reference))
    }

    fn prepare(
        &self,
        reference: &str,
        _create_lease: Option<u64>,
    ) -> Result<Box<dyn PreparedSession>, String> {
        let (directory, id) = locate(reference).map_err(|error| error.to_string())?;
        let (store, warnings) = self
            .open(&directory, &id)
            .map_err(|error| error.to_string())?;
        Ok(Box::new(PassphrasePrepared::new(store, warnings)))
    }

    fn prepare_listed(
        &self,
        root: &Path,
        workspace: &str,
        reference: &str,
        _create_lease: Option<u64>,
    ) -> Result<Box<dyn PreparedSession>, PiError> {
        let (store, warnings) = self.open_listed(root, workspace, reference)?;
        Ok(Box::new(PassphrasePrepared::new(store, warnings)))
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
            if let Some((name, preview)) = self.listing_preview(&directory, &row.id) {
                row.name = name;
                row.last_user_text = preview;
            }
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
        let (store, _) = self.open_listed(root, workspace, reference)?;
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
        let (store, _) = self.open_listed(root, workspace, reference)?;
        let result = store.delete_permanently(root, workspace);
        if result.is_err() {
            let _ = store.close();
        }
        result
    }

    fn fork(
        &self,
        reference: &str,
        before: Option<&str>,
        new_id: &str,
        request_id: Option<&str>,
    ) -> Result<Forked, ForkError> {
        let (directory, id) = locate(reference)?;
        let decoded = read_passphrase_file(&directory, &id, &self.workspace_id, &self.keys)?;
        let source = directory.join(format!("{id}{PASSPHRASE_TRANSCRIPT_SUFFIX}"));
        let (records, point) =
            crate::fork::fork_records(&decoded, &source, before, new_id, request_id)?;
        let path = write_passphrase_transcript(
            &directory,
            new_id,
            &self.workspace_id,
            &self.keys,
            &records,
        )?;
        Ok(Forked {
            path,
            id: new_id.to_owned(),
            point,
        })
    }

    fn fork_points(&self, reference: &str) -> Result<Vec<ForkPoint>, String> {
        let entries = self.entries(reference).map_err(|error| error.to_string())?;
        let leaf = entries.last().map_or("", |entry| entry.id.as_str());
        otto_transcript::fork_points(&entries, leaf).map_err(|error| error.to_string())
    }

    fn fork_context(
        &self,
        reference: &str,
        prompt: &str,
    ) -> Result<Vec<otto_core::model::Message>, String> {
        let entries = self.entries(reference).map_err(|error| error.to_string())?;
        crate::fork::fork_context_of(&entries, prompt)
    }

    fn read_transcript(
        &self,
        path: &Path,
    ) -> Result<
        (
            Vec<otto_transcript::PiEntry>,
            Vec<otto_core::model::Message>,
        ),
        String,
    > {
        use otto_fs::files::{FileDriver, JournalOpen};
        use std::io::Read;
        let (directory, name) = path
            .parent()
            .zip(path.file_name().and_then(|name| name.to_str()))
            .ok_or("not an encrypted transcript")?;
        let limit = crate::encrypted::MAX_CONTAINER_BYTES as u64;
        let mut bytes = Vec::new();
        otto_fs::PosixDriver
            .open_root(directory)
            .and_then(|root| root.open_journal(name, JournalOpen::ReadOnly))
            .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
            .map_err(|error| format!("read encrypted transcript: {error}"))?;
        if bytes.len() as u64 > limit {
            return Err("encrypted transcript exceeds the supported size".into());
        }
        let jsonl = self.transcript_jsonl(path, &bytes)?;
        let (decoded, messages) =
            Store::decode_recovery_bytes(&jsonl).map_err(|error| error.to_string())?;
        Ok((decoded.entries, messages))
    }

    fn transcript_suffix(&self) -> &'static str {
        PASSPHRASE_TRANSCRIPT_SUFFIX
    }

    fn open_recovered_child(
        &self,
        path: &Path,
        identity: (u64, u64),
        bytes: &[u8],
    ) -> Result<Store, String> {
        let (directory, stem) = path
            .parent()
            .zip(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_suffix(PASSPHRASE_TRANSCRIPT_SUFFIX)),
            )
            .ok_or("not an encrypted transcript")?;
        let unchanged = |metadata: &std::fs::Metadata, current: &[u8]| {
            otto_fs::file_identity(metadata) == identity && current == bytes
        };
        let (store, _) = Store::open_passphrase_with_keys(
            directory,
            stem,
            &self.workspace_id,
            &self.keys,
            &unchanged,
        )
        .map_err(|error| error.to_string())?;
        if let Err(error) = store.recover_passphrase(|_| false) {
            let _ = store.close();
            return Err(error.to_string());
        }
        Ok(store)
    }

    fn transcript_jsonl<'a>(
        &self,
        path: &Path,
        bytes: &'a [u8],
    ) -> Result<std::borrow::Cow<'a, [u8]>, String> {
        let stem = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(PASSPHRASE_TRANSCRIPT_SUFFIX))
            .ok_or("not an encrypted transcript")?;
        let mut jsonl = passphrase_jsonl(bytes, stem, &self.workspace_id, &self.keys)
            .map_err(|_| OPEN_FAILED.to_owned())?;
        Ok(std::borrow::Cow::Owned(std::mem::take(&mut *jsonl)))
    }
}

/// An opened, locked passphrase transcript awaiting activation. Opening
/// verified every record and removed a torn final frame; activation repairs
/// what the previous writer left unfinished, as a plaintext activation does.
struct PassphrasePrepared {
    store: Store,
    info: SessionInfo,
    warnings: Vec<Warning>,
    replayable: fn(&str) -> bool,
}

impl PassphrasePrepared {
    fn new(store: Store, warnings: Vec<Warning>) -> Self {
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
            thinking: store.recorded_thinking_level().unwrap_or_default(),
            thinking_recorded: store.recorded_thinking_level().is_some(),
            ..SessionInfo::default()
        };
        Self {
            store,
            info,
            warnings,
            replayable: |_| false,
        }
    }
}

impl PreparedSession for PassphrasePrepared {
    fn info(&self) -> SessionInfo {
        self.info.clone()
    }

    fn with_replayable(
        mut self: Box<Self>,
        replayable: fn(&str) -> bool,
    ) -> Box<dyn PreparedSession> {
        self.replayable = replayable;
        self
    }

    fn activate(self: Box<Self>) -> Result<(Arc<dyn SessionHandle>, Vec<Warning>), String> {
        let Self {
            store,
            mut warnings,
            replayable,
            ..
        } = *self;
        match store.recover_passphrase(replayable) {
            Ok(repaired) => {
                warnings.extend(repaired);
                Ok((Arc::new(store), warnings))
            }
            Err(error) => {
                let _ = store.close();
                Err(error.to_string())
            }
        }
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        self.store.close().map_err(|error| error.to_string())
    }
}
