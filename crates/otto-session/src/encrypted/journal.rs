//! Developer-only single-writer storage. The caller owns authorization and
//! supplies already-redacted record bytes. Never uses the plaintext store.
use std::io::{self, Read, Write};

use otto_platform::fsops::files::{FileRoot, JournalFile, JournalOpen};
use thiserror::Error;

use super::{
    CodecError, Context, PlaintextRecord, SessionKey, StreamPurpose, Verification, Writer,
    WriterKey, framing::FilePrefix, passphrase::PassphrasePrefix, reader::verify_with_key, verify,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Error)]
pub enum JournalError {
    #[error("invalid encrypted journal identity")]
    InvalidIdentity,
    #[error("could not access encrypted journal ({0:?})")]
    Access(io::ErrorKind),
    #[error("encrypted journal did not authenticate: {0}")]
    Codec(#[from] CodecError),
    #[error(
        "unverified journal suffix: truncation or damaged framing; later records may exist; original preserved"
    )]
    Incomplete,
    #[error("encrypted journal exceeds the supported size")]
    TooLarge,
    #[error("encrypted journal write outcome unknown; reopen and verify, do not replay")]
    CommitUnknown,
}

fn access(e: io::Error) -> JournalError {
    JournalError::Access(e.kind())
}

const RAW_KEY_SUFFIX: &str = ".ottoenc";
pub(crate) const PASSPHRASE_SUFFIX: &str = crate::PASSPHRASE_TRANSCRIPT_SUFFIX;

/// The root is the caller's already-pinned private directory, not a pathname
/// supplied by the container. A file name is always derived from its expected ID.
fn identity(id: &str, workspace: &str, suffix: &str) -> Result<(String, Context), JournalError> {
    if !crate::is_session_id(id) {
        return Err(JournalError::InvalidIdentity);
    }
    Ok((
        format!("{id}{suffix}"),
        Context::new(id, workspace, StreamPurpose::Transcript)?,
    ))
}

/// Permission to append is revoked before the first write. Only confirmed
/// durability restores it; an ambiguous outcome permanently poisons this
/// handle, even if a subsequent inspection of the file appears successful.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppendPermission {
    Ready { committed_len: usize },
    Poisoned,
}

impl AppendPermission {
    fn committed_len(self) -> Result<usize, JournalError> {
        match self {
            Self::Ready { committed_len } => Ok(committed_len),
            Self::Poisoned => Err(JournalError::CommitUnknown),
        }
    }

    fn begin_write(&mut self) {
        *self = Self::Poisoned;
    }

    fn confirmed(&mut self, committed_len: usize) {
        *self = Self::Ready { committed_len };
    }
}

/// A locked, authenticated journal. Failure after an append starts is sticky.
/// No live frontend selects this storage implementation yet.
pub struct Journal<'key> {
    file: Box<dyn JournalFile>,
    writer: Writer<'key>,
    permission: AppendPermission,
}

impl std::fmt::Debug for Journal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Journal([REDACTED])")
    }
}

impl<'key> Journal<'key> {
    pub fn create(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        key: &'key SessionKey,
    ) -> Result<Self, JournalError> {
        let (name, ctx) = identity(id, workspace, RAW_KEY_SUFFIX)?;
        Self::create_encrypted(root, &name, &[], || Ok(Writer::new(key, ctx)))
    }

    fn create_encrypted(
        root: &dyn FileRoot,
        name: &str,
        records: &[Vec<u8>],
        make_writer: impl FnOnce() -> Result<Writer<'key>, CodecError>,
    ) -> Result<Self, JournalError> {
        // Avoid allocating an orphan for an already-published ID. This check
        // is only a fast rejection: publish_journal still excludes a racing
        // creator. Do not delete temporaries by a possibly replaced name.
        match root.open_journal(name, JournalOpen::ReadOnly) {
            Ok(_) => return Err(JournalError::Access(io::ErrorKind::AlreadyExists)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(access(e)),
        }
        let mut writer = make_writer()?;
        let header = writer.prepare_header()?;
        let len = header.as_bytes().len();
        let tmp = format!(
            "{}.enc.tmp",
            otto_platform::random::random_id().map_err(access)?
        );
        let mut file = root
            .open_journal(&tmp, JournalOpen::CreateNew)
            .map_err(access)?;
        file.lock_exclusive().map_err(access)?;
        file.write_all(header.as_bytes()).map_err(access)?;
        header.commit();
        let mut len = len;
        for record in records {
            let pending = writer.prepare_record(record)?;
            len = len
                .checked_add(pending.as_bytes().len())
                .filter(|n| *n <= super::MAX_CONTAINER_BYTES)
                .ok_or(JournalError::TooLarge)?;
            file.write_all(pending.as_bytes()).map_err(access)?;
            pending.commit();
        }
        file.sync_all().map_err(access)?;
        // An uncertain publish must never remove the possible final link.
        root.publish_journal(&tmp, name).map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                access(err)
            } else {
                JournalError::CommitUnknown
            }
        })?;
        root.sync_all().map_err(|_| JournalError::CommitUnknown)?;
        Ok(Self {
            file,
            writer,
            permission: AppendPermission::Ready { committed_len: len },
        })
    }

    /// Validates all complete records *before* exposing a history or append handle.
    pub fn open(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        key: &'key SessionKey,
    ) -> Result<(Self, Vec<PlaintextRecord>), JournalError> {
        let (name, ctx) = identity(id, workspace, RAW_KEY_SUFFIX)?;
        Self::open_encrypted(root, &name, |input| verify(key, &ctx, input))
    }

    fn open_encrypted(
        root: &dyn FileRoot,
        name: &str,
        authenticate: impl FnOnce(&[u8]) -> Result<Verification<'key>, CodecError>,
    ) -> Result<(Self, Vec<PlaintextRecord>), JournalError> {
        let mut file = root
            .open_journal(name, JournalOpen::ReadWrite)
            .map_err(access)?;
        file.lock_exclusive().map_err(access)?;
        let ciphertext = read_container(file.as_mut())?;
        let len = ciphertext.len();
        let Verification::Complete(verified) = authenticate(&ciphertext)? else {
            return Err(JournalError::Incomplete);
        };
        // Under the lifetime lock, confirm durability of both the authenticated
        // container and its directory entry. A preceding creator/append may
        // have written a complete frame but lost its sync acknowledgement.
        // Never release history or append permission if either barrier fails.
        file.sync_all().map_err(|_| JournalError::CommitUnknown)?;
        root.sync_all().map_err(|_| JournalError::CommitUnknown)?;
        let (writer, records) = verified.into_parts();
        Ok((
            Self {
                file,
                writer,
                permission: AppendPermission::Ready { committed_len: len },
            },
            records,
        ))
    }

    /// The metadata of the locked journal file, for an identity check before
    /// the file is moved or removed.
    pub(crate) fn file_metadata(&self) -> io::Result<std::fs::Metadata> {
        self.file.metadata()
    }

    /// Checks room for an append and, optionally, one subsequent record, without
    /// preparing a frame or changing writer state. Lengths are encoded plaintext.
    pub(crate) fn check_append(
        &self,
        record_len: usize,
        reserve_record_len: Option<usize>,
    ) -> Result<(), JournalError> {
        let mut end = self.permission.committed_len()?;
        let mut records = self.writer.committed_records();
        for len in std::iter::once(record_len).chain(reserve_record_len) {
            records += 1;
            if len > super::MAX_RECORD_BYTES {
                return Err(CodecError::LimitExceeded.into());
            }
            if records > super::MAX_RECORDS {
                return Err(JournalError::TooLarge);
            }
            end += super::FRAME_BYTES + super::TAG_BYTES + len;
            if end > super::MAX_CONTAINER_BYTES {
                return Err(JournalError::TooLarge);
            }
        }
        Ok(())
    }

    /// Input is a *recording copy* after redaction, not a live provider request.
    pub fn append_redacted(&mut self, record: &[u8]) -> Result<(), JournalError> {
        let len = self.permission.committed_len()?;
        let pending = self.writer.prepare_record(record)?;
        let end = len
            .checked_add(pending.as_bytes().len())
            .filter(|n| *n <= super::MAX_CONTAINER_BYTES)
            .ok_or(JournalError::TooLarge)?;
        // Pre-I/O rejection remains retryable; once writing starts, even an
        // error reported after sync does not permit replay on this handle.
        self.permission.begin_write();
        self.file
            .write_all(pending.as_bytes())
            .and_then(|()| self.file.sync_all())
            .map_err(|_| JournalError::CommitUnknown)?;
        pending.commit();
        self.permission.confirmed(end);
        Ok(())
    }
}

/// Reads a whole container, refusing one past the supported size.
fn read_container(file: &mut dyn JournalFile) -> Result<Vec<u8>, JournalError> {
    let limit = super::MAX_CONTAINER_BYTES;
    if file.metadata().map_err(access)?.len() > limit as u64 {
        return Err(JournalError::TooLarge);
    }
    let mut ciphertext = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut ciphertext)
        .map_err(access)?;
    if ciphertext.len() > limit {
        return Err(JournalError::TooLarge);
    }
    Ok(ciphertext)
}

impl Journal<'static> {
    /// Creates `<id>.jsonl.ottoenc` in the caller's pinned root, exclusively.
    /// The passphrase must contain 1–1024 bytes and is not retained; the journal
    /// owns a derived key. Key derivation is synchronous and uses 64 MiB per call.
    /// Does not read, write, or migrate a plaintext or raw-key transcript.
    pub fn create_with_passphrase(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        passphrase: &[u8],
    ) -> Result<Self, JournalError> {
        Self::create_with_passphrase_records(root, id, workspace, passphrase, &[])
    }

    /// Seeds the unpublished file so a crash cannot expose an incomplete Pi bootstrap.
    pub(crate) fn create_with_passphrase_records(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        passphrase: &[u8],
        records: &[Vec<u8>],
    ) -> Result<Self, JournalError> {
        let (name, ctx) = identity(id, workspace, PASSPHRASE_SUFFIX)?;
        Self::create_encrypted(root, &name, records, || {
            let prefix = PassphrasePrefix::generate()?;
            let key = prefix.derive_key(passphrase)?;
            Ok(Writer::with_key(
                WriterKey::Derived(key),
                FilePrefix::Passphrase(prefix),
                ctx,
            ))
        })
    }

    /// Reads and authenticates `<id>.jsonl.ottoenc` without locking it and
    /// without an append handle, so a transcript another handle holds open
    /// can still be read. Only a complete container is returned: a frame
    /// that a writer is appending reads as [`JournalError::Incomplete`].
    pub(crate) fn read_with_passphrase(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        passphrase: &[u8],
    ) -> Result<Vec<PlaintextRecord>, JournalError> {
        let (name, ctx) = identity(id, workspace, PASSPHRASE_SUFFIX)?;
        let mut file = root
            .open_journal(&name, JournalOpen::ReadOnly)
            .map_err(access)?;
        let ciphertext = read_container(file.as_mut())?;
        let prefix = PassphrasePrefix::parse(&ciphertext)?;
        let key = prefix.derive_key(passphrase)?;
        match verify_with_key(
            WriterKey::Derived(key),
            FilePrefix::Passphrase(prefix),
            &ctx,
            &ciphertext,
        )? {
            Verification::Complete(verified) => Ok(verified.into_parts().1),
            Verification::IncompleteTail(_) => Err(JournalError::Incomplete),
        }
    }

    /// Opens only `<id>.jsonl.ottoenc`. Returns no history or append handle on
    /// authentication or durability failure, and never falls back to plaintext
    /// or raw-key storage. As for create, the passphrase is not retained.
    pub fn open_with_passphrase(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        passphrase: &[u8],
    ) -> Result<(Self, Vec<PlaintextRecord>), JournalError> {
        let (name, ctx) = identity(id, workspace, PASSPHRASE_SUFFIX)?;
        Self::open_encrypted(root, &name, |input| {
            let prefix = PassphrasePrefix::parse(input)?;
            let key = prefix.derive_key(passphrase)?;
            verify_with_key(
                WriterKey::Derived(key),
                FilePrefix::Passphrase(prefix),
                &ctx,
                input,
            )
        })
    }
}
