//! Experimental Pi transcript I/O; not selected by a frontend.

use super::open::OpenedJournal;
use super::*;
use crate::encrypted::journal::{Journal, PASSPHRASE_SUFFIX};
use otto_platform::fsops::PosixDriver;
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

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
            state.file = Some(StoreJournal::Passphrase(Box::new(journal)));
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
                file: StoreJournal::Passphrase(Box::new(journal)),
                file_bytes: bytes.len() as i64,
            },
            driver,
            lease::new_keeper(),
            None,
        ))
    }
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
