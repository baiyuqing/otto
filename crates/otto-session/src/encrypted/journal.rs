//! Developer-only single-writer storage. The caller owns authorization and
//! supplies already-redacted record bytes. Never uses the plaintext store.
use std::io::{self, Read, Write};

use otto_platform::fsops::files::{FileRoot, JournalFile, JournalOpen};
use thiserror::Error;

use super::{
    CodecError, Context, PlaintextRecord, SessionKey, StreamPurpose, Verification, Writer, verify,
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

/// The root is the caller's already-pinned private directory, not a pathname
/// supplied by the container. A file name is always derived from its expected ID.
fn identity(id: &str, workspace: &str) -> Result<(String, Context), JournalError> {
    if !crate::is_session_id(id) {
        return Err(JournalError::InvalidIdentity);
    }
    Ok((
        format!("{id}.ottoenc"),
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

impl<'key> Journal<'key> {
    pub fn create(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        key: &'key SessionKey,
    ) -> Result<Self, JournalError> {
        let (name, ctx) = identity(id, workspace)?;
        // Avoid allocating an orphan for an already-published ID. This check
        // is only a fast rejection: publish_journal still excludes a racing
        // creator. Do not delete temporaries by a possibly replaced name.
        match root.open_journal(&name, JournalOpen::ReadOnly) {
            Ok(_) => return Err(JournalError::Access(io::ErrorKind::AlreadyExists)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(access(e)),
        }
        let mut writer = Writer::new(key, ctx);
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
        file.write_all(header.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(access)?;
        // An uncertain publish must never remove the possible final link.
        root.publish_journal(&tmp, &name).map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                access(err)
            } else {
                JournalError::CommitUnknown
            }
        })?;
        root.sync_all().map_err(|_| JournalError::CommitUnknown)?;
        header.commit();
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
        let (name, ctx) = identity(id, workspace)?;
        let mut file = root
            .open_journal(&name, JournalOpen::ReadWrite)
            .map_err(access)?;
        file.lock_exclusive().map_err(access)?;
        let limit = super::MAX_CONTAINER_BYTES;
        if file.metadata().map_err(access)?.len() > limit as u64 {
            return Err(JournalError::TooLarge);
        }
        let mut ciphertext = Vec::new();
        (&mut *file)
            .take(limit as u64 + 1)
            .read_to_end(&mut ciphertext)
            .map_err(access)?;
        let len = ciphertext.len();
        if len > limit {
            return Err(JournalError::TooLarge);
        }
        let Verification::Complete(verified) = verify(key, &ctx, &ciphertext)? else {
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
