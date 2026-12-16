//! Experimental Pi transcript I/O; not selected by a frontend.

use super::open::OpenedJournal;
use super::*;
use crate::encrypted::journal::{Journal, JournalError, OpenCheck, Opened, PASSPHRASE_SUFFIX};
use crate::encrypted::{CodecError, MAX_CONTAINER_BYTES, MAX_RECORD_BYTES, PassphraseKeys};
use otto_fs::PosixDriver;
use otto_transcript::{
    ListResult, SessionInfo, TURN_CUSTOM_TYPE, TurnOutcome, TurnRecord, decode_turn_record,
    encode_turn_record,
};
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct PassphraseJournal {
    journal: Journal<'static>,
    active: Option<TerminalReservation>,
}

struct TerminalReservation {
    turn_id: String,
    encoded_len: usize,
}

impl std::fmt::Debug for TerminalReservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TerminalReservation([REDACTED])")
    }
}

impl PassphraseJournal {
    fn new(journal: Journal<'static>) -> Self {
        Self {
            journal,
            active: None,
        }
    }

    pub(super) fn metadata(&self) -> std::io::Result<std::fs::Metadata> {
        self.journal.file_metadata()
    }

    pub(super) fn append(&mut self, encoded: &[u8]) -> Result<(), PiError> {
        let reserved = self.active.as_ref().map(|turn| turn.encoded_len);
        self.journal
            .check_append(encoded.len(), reserved)
            .map_err(append_error)?;
        self.journal.append_redacted(encoded).map_err(append_error)
    }

    /// Reservation state changes only after the corresponding frame is durable.
    pub(super) fn append_turn(&mut self, entry: &mut PiEntry) -> Result<i64, PiError> {
        let record = entry
            .custom
            .as_ref()
            .and_then(|custom| custom.data.as_deref())
            .and_then(|data| decode_turn_record(data.get()))
            .ok_or_else(|| PiError::invalid("malformed encrypted otto.turn data"))?;
        let encoded = match record {
            TurnRecord::Started { turn_id, .. } => {
                if self.active.is_some() {
                    return Err(PiError::invalid("an encrypted turn is already active"));
                }
                let reserve = TerminalReservation::new(turn_id)?;
                let encoded = encode_pi_record(PiRecord::Entry(entry))?;
                self.journal
                    .check_append(encoded.len(), Some(reserve.encoded_len))
                    .map_err(append_error)?;
                self.journal
                    .append_redacted(&encoded)
                    .map_err(append_error)?;
                self.active = Some(reserve);
                encoded
            }
            TurnRecord::Ended {
                turn_id, outcome, ..
            } => {
                if !self
                    .active
                    .as_ref()
                    .is_some_and(|turn| turn.turn_id == turn_id)
                {
                    return Err(PiError::invalid(
                        "encrypted turn end does not match an active turn",
                    ));
                }
                // Prefer the original entry. On pre-I/O capacity rejection,
                // fall back to the existing outcome without optional data.
                let encoded = match self.encode_end(entry) {
                    Err(err)
                        if matches!(
                            err.kind(),
                            PiErrorKind::EntryTooLarge | PiErrorKind::FileTooLarge
                        ) =>
                    {
                        entry.custom = Some(terminal_custom(turn_id, outcome)?);
                        self.encode_end(entry)?
                    }
                    result => result?,
                };
                self.journal
                    .append_redacted(&encoded)
                    .map_err(append_error)?;
                self.active = None;
                encoded
            }
        };
        Ok(encoded.len() as i64 + 1)
    }

    fn encode_end(&self, entry: &PiEntry) -> Result<Vec<u8>, PiError> {
        let encoded = encode_pi_record(PiRecord::Entry(entry))?;
        self.journal
            .check_append(encoded.len(), None)
            .map_err(append_error)?;
        Ok(encoded)
    }
}

impl TerminalReservation {
    fn new(turn_id: String) -> Result<Self, PiError> {
        // A Start and all subsequent store-generated Pi IDs are eight hex
        // digits; UTC RFC3339 timestamps are at most 30 ASCII bytes. Encode
        // every outcome to account for the Pi envelope and turn-ID escaping.
        let mut template = PiEntry::new(
            "custom",
            "00000000",
            Some("00000001".into()),
            "2000-01-01T00:00:00.123456789Z",
        );
        let mut encoded_len = 0;
        for outcome in [
            TurnOutcome::Completed,
            TurnOutcome::Failed,
            TurnOutcome::Cancelled,
        ] {
            template.custom = Some(terminal_custom(turn_id.clone(), outcome)?);
            encoded_len = encoded_len.max(encode_pi_record(PiRecord::Entry(&template))?.len());
        }
        Ok(Self {
            turn_id,
            encoded_len,
        })
    }
}

fn terminal_custom(turn_id: String, outcome: TurnOutcome) -> Result<PiCustom, PiError> {
    Ok(PiCustom {
        custom_type: TURN_CUSTOM_TYPE.into(),
        data: Some(raw_value(encode_turn_record(&TurnRecord::ended(
            turn_id, outcome,
        )))?),
    })
}

fn append_error(error: JournalError) -> PiError {
    match error {
        JournalError::TooLarge => PiError::size(PiErrorKind::FileTooLarge, MAX_CONTAINER_BYTES),
        JournalError::Codec(CodecError::LimitExceeded) => {
            PiError::size(PiErrorKind::EntryTooLarge, MAX_RECORD_BYTES)
        }
        error => PiError::fatal(error),
    }
}

/// What a lazy passphrase store creates its transcript with on its first
/// durable write: the workspace ID, the process keys and, for a sub-agent
/// transcript, the parent session transcript it is keyed from.
pub(crate) struct PendingPassphrase {
    workspace_id: String,
    keys: Arc<PassphraseKeys>,
    parent: Option<PathBuf>,
}

impl std::fmt::Debug for PendingPassphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PendingPassphrase([REDACTED])")
    }
}

fn passphrase_keys(passphrase: &[u8]) -> Result<Arc<PassphraseKeys>, PiError> {
    PassphraseKeys::new(Zeroizing::new(passphrase.to_vec()))
        .map(Arc::new)
        .map_err(storage_error)
}

impl Store {
    /// Creates an encrypted Pi transcript in an existing pinned directory.
    /// `workspace_id` must be the independently resolved stable workspace ID.
    /// This draft does not enable failover or recovery replay.
    pub fn create_passphrase_transcript(
        directory: &Path,
        header: Header,
        workspace_id: &str,
        passphrase: &[u8],
    ) -> Result<Self, PiError> {
        let id = header.id.clone();
        let store = Self::passphrase_lazy_at(
            directory.join(format!("{id}{PASSPHRASE_SUFFIX}")),
            header,
            PendingPassphrase {
                workspace_id: workspace_id.to_owned(),
                keys: passphrase_keys(passphrase)?,
                parent: None,
            },
        )?;
        store.lock()?.ensure_file()?;
        Ok(store)
    }

    /// A passphrase store that writes nothing until its first durable write,
    /// which creates `<session directory>/<id>.jsonl.ottoenc` under `root`, as
    /// a plaintext lazy store creates `<id>.jsonl`. No lease directory is
    /// created: the encrypted journal's exclusive lock is the single-writer
    /// guarantee.
    pub fn create_passphrase_lazy(
        root: &Path,
        header: Header,
        workspace_id: &str,
        keys: Arc<PassphraseKeys>,
    ) -> Result<Self, PiError> {
        let directory = crate::list::session_directory(root, &header.workspace)?;
        let path = directory.join(format!("{}{PASSPHRASE_SUFFIX}", header.id));
        Self::passphrase_lazy_at(
            path,
            header,
            PendingPassphrase {
                workspace_id: workspace_id.to_owned(),
                keys,
                parent: None,
            },
        )
    }

    /// A lazy sub-agent transcript `<parent stem>/<name>.jsonl.ottoenc` of the
    /// session transcript `parent`, where `name` is `<task>-<header ID>`. Its
    /// first durable write creates the directory and the file, keyed from the
    /// parent's container prefix, so the parent must have been written by then.
    pub fn create_passphrase_child_lazy(
        parent: &Path,
        name: &str,
        header: Header,
        workspace_id: &str,
        keys: Arc<PassphraseKeys>,
    ) -> Result<Self, PiError> {
        if crate::transcript_stem(
            parent
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default(),
        )
        .is_none_or(|stem| !crate::is_session_id(stem))
            || !parent.to_string_lossy().ends_with(PASSPHRASE_SUFFIX)
        {
            return Err(PiError::invalid("not an encrypted session transcript path"));
        }
        let path = crate::transcript_stem_path(parent).join(format!("{name}{PASSPHRASE_SUFFIX}"));
        let store = Self::passphrase_lazy_at(
            path,
            header,
            PendingPassphrase {
                workspace_id: workspace_id.to_owned(),
                keys,
                parent: Some(parent.to_path_buf()),
            },
        )?;
        store.lock()?.parent_session = Some(parent.to_string_lossy().into_owned());
        Ok(store)
    }

    fn passphrase_lazy_at(
        path: PathBuf,
        header: Header,
        pending: PendingPassphrase,
    ) -> Result<Self, PiError> {
        let store = Self::create_lazy_with_driver_and_keeper(
            PathBuf::new(),
            header,
            Arc::new(PosixDriver),
            lease::new_keeper(),
        )?;
        {
            let mut state = store.lock()?;
            state.file_path = Some(path);
            state.passphrase_create = Some(pending);
        }
        Ok(store)
    }

    /// Opens only the specified encrypted transcript, without plaintext
    /// fallback, as [`Self::open_passphrase_with_keys`].
    pub fn open_passphrase_transcript(
        directory: &Path,
        id: &str,
        workspace_id: &str,
        passphrase: &[u8],
    ) -> Result<(Self, Vec<Warning>), PiError> {
        let keys = passphrase_keys(passphrase)?;
        Self::open_passphrase_with_keys(directory, id, workspace_id, &keys, &|_, _| true)
    }

    /// Opens and locks the session or sub-agent transcript
    /// `<directory>/<stem>.jsonl.ottoenc`. As a plaintext transcript's
    /// incomplete final line is truncated, a final frame that extends past
    /// the end of the file is removed, with a warning, once the frames before
    /// it resolve to a valid session; the removed ciphertext is first
    /// appended to `<stem>.jsonl.ottoenc.torn`. Dangling tool calls and an
    /// interrupted turn are left for [`Self::recover_passphrase`]. `check`
    /// receives the locked file's metadata and contents first; when it
    /// returns false nothing is changed and the open fails.
    pub(crate) fn open_passphrase_with_keys(
        directory: &Path,
        stem: &str,
        workspace_id: &str,
        keys: &PassphraseKeys,
        check: OpenCheck<'_>,
    ) -> Result<(Self, Vec<Warning>), PiError> {
        let driver = Arc::new(PosixDriver);
        let root = driver.open_root(directory).map_err(storage_error)?;
        let path = encrypted_path(directory, stem);
        let opened = Journal::open_with_keys(root.as_ref(), stem, workspace_id, keys, check)
            .map_err(storage_error)?;
        let (journal, records, warnings) = match opened {
            Opened::Complete(journal, records) => (journal, records, Vec::new()),
            Opened::TornTail(torn) => {
                // Truncate only a transcript that the checks below accept.
                let prefix = decode_records(torn.records())?;
                if !stem.ends_with(&prefix.header.id) {
                    return Err(PiError::invalid("encrypted Pi session ID mismatch"));
                }
                resolve_pi_store_state(&prefix)?;
                let (journal, records, saved) =
                    torn.discard_tail(root.as_ref()).map_err(storage_error)?;
                let warning = Warning::new(format!(
                    "truncated incomplete final encrypted frame at {path}; the removed bytes were appended to {}",
                    directory.join(saved).display()
                ));
                (journal, records, vec![warning])
            }
        };
        let file_bytes = records
            .iter()
            .map(|record| record.as_bytes().len() + 1)
            .sum::<usize>();
        let decoded = decode_records(&records)?;
        let state = resolve_pi_store_state(&decoded)?;
        if !stem.ends_with(&state.header.id) {
            return Err(PiError::invalid("encrypted Pi session ID mismatch"));
        }
        let store = Self::from_resolved_state(
            state,
            decoded.entries,
            OpenedJournal {
                path,
                file: StoreJournal::Passphrase(Box::new(PassphraseJournal::new(journal))),
                file_bytes: file_bytes as i64,
            },
            driver,
            lease::new_keeper(),
            None,
        );
        Ok((store, warnings))
    }

    /// Settles what the previous writer of an opened encrypted transcript
    /// left unfinished, as opening a plaintext transcript does: repairs its
    /// dangling tool calls, unless `replayable` accepts all of them, and
    /// records a [`Recovery`] for them and for an interrupted turn.
    pub(crate) fn recover_passphrase(
        &self,
        replayable: fn(&str) -> bool,
    ) -> Result<Vec<Warning>, PiError> {
        let interrupted_turn = otto_transcript::Session::interrupted_turn(self);
        self.recover(interrupted_turn, None, replayable)
    }
}

impl StoreState {
    /// Writes the bootstrap records into the new `path` in `directory`,
    /// published only once complete, and opens it for appends.
    pub(super) fn create_passphrase_file(
        &mut self,
        directory: &dyn otto_fs::files::FileRoot,
        path: &Path,
        pending: PendingPassphrase,
    ) -> Result<(), PiError> {
        let mut records = Zeroizing::new(Vec::new());
        let (file_bytes, entries) = self.write_initial_records(|encoded| {
            let len = (encoded.len() + 1) as i64;
            records.push(encoded);
            Ok(len)
        })?;
        let journal = match &pending.parent {
            None => Journal::create_session(
                directory,
                &self.header.id,
                &pending.workspace_id,
                &pending.keys,
                &records,
            ),
            Some(parent) => {
                let stem = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(crate::transcript_stem)
                    .ok_or_else(|| PiError::invalid("invalid encrypted transcript name"))?;
                let parent_name = parent
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| PiError::invalid("invalid encrypted parent transcript"))?;
                let parent_root = PosixDriver
                    .open_root(parent.parent().unwrap_or(Path::new("")))
                    .map_err(storage_error)?;
                Journal::create_child(
                    directory,
                    stem,
                    &pending.workspace_id,
                    &pending.keys,
                    parent_root.as_ref(),
                    parent_name,
                    &records,
                )
            }
        }
        .map_err(storage_error)?;
        self.path = path.to_string_lossy().into_owned();
        self.leaf_id = entries.last().map(|entry| entry.id.clone());
        self.entry_ids = entries.iter().map(|entry| entry.id.clone()).collect();
        self.entries = entries;
        self.deferred_custom_entries.clear();
        self.initial_thinking_pending = false;
        self.file_bytes = file_bytes;
        self.file = Some(StoreJournal::Passphrase(Box::new(PassphraseJournal::new(
            journal,
        ))));
        Ok(())
    }
}

/// The entries of `<directory>/<stem>.jsonl.ottoenc`, read without locking
/// it, so a transcript that a writer holds open can still be read. Only a
/// complete container is read: a frame still being appended fails the read.
pub(crate) fn read_passphrase_entries(
    directory: &Path,
    stem: &str,
    workspace_id: &str,
    keys: &PassphraseKeys,
) -> Result<Vec<PiEntry>, PiError> {
    read_passphrase_file(directory, stem, workspace_id, keys).map(|decoded| decoded.entries)
}

/// [`read_passphrase_entries`] with the Pi header.
pub(crate) fn read_passphrase_file(
    directory: &Path,
    stem: &str,
    workspace_id: &str,
    keys: &PassphraseKeys,
) -> Result<otto_transcript::PiFile, PiError> {
    let root = PosixDriver.open_root(directory).map_err(storage_error)?;
    let records =
        Journal::read_with_keys(root.as_ref(), stem, workspace_id, keys).map_err(storage_error)?;
    let decoded = decode_records(&records)?;
    if !stem.ends_with(&decoded.header.id) {
        return Err(PiError::invalid("encrypted Pi session ID mismatch"));
    }
    Ok(decoded)
}

/// Writes the new session transcript `<directory>/<id>.jsonl.ottoenc` with
/// the encoded Pi `records`, header first, published only once complete.
pub(crate) fn write_passphrase_transcript(
    directory: &Path,
    id: &str,
    workspace_id: &str,
    keys: &PassphraseKeys,
    records: &[Vec<u8>],
) -> Result<PathBuf, PiError> {
    let root = PosixDriver.open_root(directory).map_err(storage_error)?;
    let journal = Journal::create_session(root.as_ref(), id, workspace_id, keys, records)
        .map_err(storage_error)?;
    drop(journal);
    Ok(PathBuf::from(encrypted_path(directory, id)))
}

/// The Pi JSONL of `<stem>.jsonl.ottoenc` from `bytes`, its contents as the
/// caller read them, as [`decode_passphrase_bytes`] authenticates them. A
/// frame still being appended at the end is left out.
///
/// [`decode_passphrase_bytes`]: crate::encrypted::journal::decode_passphrase_bytes
pub(crate) fn passphrase_jsonl(
    bytes: &[u8],
    stem: &str,
    workspace_id: &str,
    keys: &PassphraseKeys,
) -> Result<Zeroizing<Vec<u8>>, PiError> {
    let records =
        crate::encrypted::journal::decode_passphrase_bytes(bytes, stem, workspace_id, keys)
            .map_err(storage_error)?;
    records_jsonl(&records)
}

fn records_jsonl(
    records: &[crate::encrypted::PlaintextRecord],
) -> Result<Zeroizing<Vec<u8>>, PiError> {
    let mut bytes = Zeroizing::new(Vec::new());
    for record in records {
        let record = record.as_bytes();
        if record.is_empty() || record.contains(&b'\n') {
            return Err(PiError::invalid("invalid encrypted Pi record framing"));
        }
        bytes.extend_from_slice(record);
        bytes.push(b'\n');
    }
    Ok(bytes)
}

fn decode_records(
    records: &[crate::encrypted::PlaintextRecord],
) -> Result<otto_transcript::PiFile, PiError> {
    otto_transcript::decode_pi_file(&records_jsonl(records)?)
}

/// Upper bound on the directory entries [`list_passphrase_transcripts`] reads.
const MAX_LISTED_DIRECTORY_ENTRIES: usize = 65_536;

/// The passphrase transcripts in `directory`, newest modified first, capped at
/// `limit` (1 to [`crate::MAX_LIST_SESSIONS`]).
///
/// A file is listed when its name is `<id>.jsonl.ottoenc` with a valid session
/// ID and its first bytes are the passphrase container marker. No key is
/// derived and no record is read, so a listed file can still fail to open with
/// a given passphrase. Each row sets only `path`, `id` and `modified`; `current`
/// is false. A candidate that cannot be opened or read is counted in `skipped`.
/// A missing directory lists nothing. Read-only opens take no writer lock.
pub fn list_passphrase_transcripts(directory: &Path, limit: usize) -> Result<ListResult, PiError> {
    if !(1..=crate::MAX_LIST_SESSIONS).contains(&limit) {
        return Err(PiError::other(format!(
            "list limit must be between 1 and {}",
            crate::MAX_LIST_SESSIONS
        )));
    }
    let (found, skipped) = scan_passphrase_transcripts(directory)?;
    let mut result = ListResult {
        skipped: i64::try_from(skipped).unwrap_or(i64::MAX),
        ..ListResult::default()
    };
    for (id, metadata) in found {
        result.sessions.push(SessionInfo {
            path: encrypted_path(directory, &id),
            id,
            modified: crate::list::modified_time(&metadata),
            ..SessionInfo::default()
        });
    }
    result.sessions.sort_by(|left, right| {
        right
            .modified
            .cmp(&left.modified)
            .then_with(|| right.path.cmp(&left.path))
    });
    result.sessions.truncate(limit);
    Ok(result)
}

/// The IDs and metadata of the `<id>.jsonl.ottoenc` files in `directory`
/// that start with the passphrase container marker, in directory order, and
/// the number of candidates that could not be read or lack the marker. A
/// missing directory has none. No key is derived and no record is read.
pub(crate) fn scan_passphrase_transcripts(
    directory: &Path,
) -> Result<(Vec<(String, std::fs::Metadata)>, usize), PiError> {
    use std::io::Read;

    let root = match PosixDriver.open_root(directory) {
        Ok(root) => root,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), 0));
        }
        Err(error) => return Err(storage_error(error)),
    };
    let names = root
        .list_names(MAX_LISTED_DIRECTORY_ENTRIES)
        .map_err(storage_error)?;
    let mut found = Vec::new();
    let mut skipped = 0usize;
    for name in names {
        let Some(id) = name
            .strip_suffix(PASSPHRASE_SUFFIX)
            .filter(|id| crate::is_session_id(id))
        else {
            continue;
        };
        let listed = root
            .open_journal(&name, JournalOpen::ReadOnly)
            .and_then(|mut file| {
                let mut marker = [0; crate::encrypted::PASSPHRASE_MARKER_BYTES];
                file.read_exact(&mut marker)?;
                Ok((marker, file.metadata()?))
            });
        match listed {
            Ok((marker, metadata)) if crate::encrypted::has_passphrase_marker(&marker) => {
                found.push((id.to_owned(), metadata));
            }
            Ok(_) | Err(_) => skipped = skipped.saturating_add(1),
        }
    }
    Ok((found, skipped))
}

fn encrypted_path(directory: &Path, stem: &str) -> String {
    directory
        .join(format!("{stem}{PASSPHRASE_SUFFIX}"))
        .to_string_lossy()
        .into_owned()
}

fn storage_error(error: impl std::fmt::Display) -> PiError {
    PiError::other(format!("encrypted transcript: {error}"))
}
