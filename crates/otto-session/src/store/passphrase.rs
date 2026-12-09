//! Experimental Pi transcript I/O; not selected by a frontend.

use super::open::OpenedJournal;
use super::*;
use crate::encrypted::journal::{Journal, JournalError, PASSPHRASE_SUFFIX};
use crate::encrypted::{CodecError, MAX_CONTAINER_BYTES, MAX_RECORD_BYTES};
use otto_core::session::{
    ListResult, SessionInfo, TURN_CUSTOM_TYPE, TurnOutcome, TurnRecord, decode_turn_record,
    encode_turn_record,
};
use otto_platform::fsops::PosixDriver;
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

impl Store {
    /// Creates an encrypted Pi transcript in an existing pinned directory.
    /// `workspace_id` must be the independently resolved stable workspace ID.
    /// This draft does not enable failover, recovery replay or child sessions.
    pub fn create_passphrase_transcript(
        directory: &Path,
        header: Header,
        workspace_id: &str,
        passphrase: &[u8],
    ) -> Result<Self, PiError> {
        let driver = Arc::new(PosixDriver);
        let store = Self::create_lazy_with_driver_and_keeper(
            directory,
            header,
            driver.clone(),
            lease::new_keeper(),
        )?;
        {
            let mut state = store.lock()?;
            let mut records = Zeroizing::new(Vec::new());
            let (file_bytes, entries) = state.write_initial_records(|encoded| {
                let len = (encoded.len() + 1) as i64;
                records.push(encoded);
                Ok(len)
            })?;
            let root = driver.open_root(directory).map_err(storage_error)?;
            let journal = Journal::create_with_passphrase_records(
                root.as_ref(),
                &state.header.id,
                workspace_id,
                passphrase,
                &records,
            )
            .map_err(storage_error)?;
            state.path = encrypted_path(directory, &state.header.id);
            state.leaf_id = entries.last().map(|entry| entry.id.clone());
            state.entry_ids = entries.iter().map(|entry| entry.id.clone()).collect();
            state.entries = entries;
            state.file_bytes = file_bytes;
            state.file = Some(StoreJournal::Passphrase(Box::new(PassphraseJournal::new(
                journal,
            ))));
        }
        Ok(store)
    }

    /// Opens only the specified encrypted transcript, without plaintext
    /// fallback or repair. Interrupted turns are not reopened in this draft.
    pub fn open_passphrase_transcript(
        directory: &Path,
        id: &str,
        workspace_id: &str,
        passphrase: &[u8],
    ) -> Result<Self, PiError> {
        let driver = Arc::new(PosixDriver);
        let root = driver.open_root(directory).map_err(storage_error)?;
        let (journal, records) =
            Journal::open_with_passphrase(root.as_ref(), id, workspace_id, passphrase)
                .map_err(storage_error)?;
        let mut bytes = Zeroizing::new(Vec::new());
        for record in &records {
            let record = record.as_bytes();
            if record.is_empty() || record.contains(&b'\n') {
                return Err(PiError::invalid("invalid encrypted Pi record framing"));
            }
            bytes.extend_from_slice(record);
            bytes.push(b'\n');
        }
        let decoded = otto_core::session::decode_pi_file(&bytes)?;
        let state = resolve_pi_store_state(&decoded)?;
        if state.header.id != id {
            return Err(PiError::invalid("encrypted Pi session ID mismatch"));
        }
        if state.interrupted_turn.is_some() || !pending_tool_calls(&state.messages)?.is_empty() {
            return Err(PiError::invalid(
                "interrupted encrypted transcript cannot be resumed",
            ));
        }
        Ok(Self::from_resolved_state(
            state,
            decoded.entries,
            OpenedJournal {
                path: encrypted_path(directory, id),
                file: StoreJournal::Passphrase(Box::new(PassphraseJournal::new(journal))),
                file_bytes: bytes.len() as i64,
            },
            driver,
            lease::new_keeper(),
            None,
        ))
    }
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
    use std::io::Read;

    if !(1..=crate::MAX_LIST_SESSIONS).contains(&limit) {
        return Err(PiError::other(format!(
            "list limit must be between 1 and {}",
            crate::MAX_LIST_SESSIONS
        )));
    }
    let root = match PosixDriver.open_root(directory) {
        Ok(root) => root,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ListResult::default());
        }
        Err(error) => return Err(storage_error(error)),
    };
    let names = root
        .list_names(MAX_LISTED_DIRECTORY_ENTRIES)
        .map_err(storage_error)?;
    let mut result = ListResult::default();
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
                result.sessions.push(SessionInfo {
                    path: encrypted_path(directory, id),
                    id: id.to_owned(),
                    modified: crate::list::modified_time(&metadata),
                    ..SessionInfo::default()
                });
            }
            Ok(_) | Err(_) => result.skipped = result.skipped.saturating_add(1),
        }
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

fn encrypted_path(directory: &Path, id: &str) -> String {
    directory
        .join(format!("{id}{PASSPHRASE_SUFFIX}"))
        .to_string_lossy()
        .into_owned()
}

fn storage_error(error: impl std::fmt::Display) -> PiError {
    PiError::other(format!("encrypted transcript: {error}"))
}
