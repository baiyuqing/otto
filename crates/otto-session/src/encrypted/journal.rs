//! Developer-only single-writer storage. The caller owns authorization and
//! supplies already-redacted record bytes. Never uses the plaintext store.
use std::io::{self, Read, Seek, SeekFrom, Write};

use otto_platform::fsops::files::{FileRoot, JournalFile, JournalOpen};
use thiserror::Error;

use zeroize::Zeroizing;

use super::{
    CodecError, Context, PlaintextRecord, SessionKey, StreamPurpose, Verification, VerifiedPrefix,
    Writer, WriterKey,
    framing::FilePrefix,
    passphrase::{PASSPHRASE_PREFIX_BYTES, PassphraseKeys, PassphraseKind, PassphrasePrefix},
    reader::verify_with_key,
    verify,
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
    #[error("encrypted journal changed since it was read")]
    Changed,
}

/// A check of the locked file's metadata and contents before the container
/// is authenticated or changed.
pub(crate) type OpenCheck<'a> = &'a dyn Fn(&std::fs::Metadata, &[u8]) -> bool;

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

    /// Validates all complete records *before* exposing a history or append
    /// handle. A container whose last frame extends past EOF is refused.
    pub fn open(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        key: &'key SessionKey,
    ) -> Result<(Self, Vec<PlaintextRecord>), JournalError> {
        let (name, ctx) = identity(id, workspace, RAW_KEY_SUFFIX)?;
        match Self::open_encrypted(root, &name, &|_, _| true, |input| verify(key, &ctx, input))? {
            Opened::Complete(journal, records) => Ok((journal, records)),
            Opened::TornTail(_) => Err(JournalError::Incomplete),
        }
    }

    fn open_encrypted(
        root: &dyn FileRoot,
        name: &str,
        check: OpenCheck<'_>,
        authenticate: impl FnOnce(&[u8]) -> Result<Verification<'key>, CodecError>,
    ) -> Result<Opened<'key>, JournalError> {
        let mut file = root
            .open_journal(name, JournalOpen::ReadWrite)
            .map_err(access)?;
        file.lock_exclusive().map_err(access)?;
        let mut ciphertext = read_container(file.as_mut())?;
        if !check(&file.metadata().map_err(access)?, &ciphertext) {
            return Err(JournalError::Changed);
        }
        let len = ciphertext.len();
        let verified = match authenticate(&ciphertext)? {
            Verification::Complete(verified) => verified,
            Verification::IncompleteTail(prefix) => {
                let tail = ciphertext.split_off(prefix.verified_bytes());
                return Ok(Opened::TornTail(TornJournal {
                    file,
                    name: name.to_owned(),
                    tail,
                    prefix,
                }));
            }
        };
        // Under the lifetime lock, confirm durability of both the authenticated
        // container and its directory entry. A preceding creator/append may
        // have written a complete frame but lost its sync acknowledgement.
        // Never release history or append permission if either barrier fails.
        file.sync_all().map_err(|_| JournalError::CommitUnknown)?;
        root.sync_all().map_err(|_| JournalError::CommitUnknown)?;
        let (writer, records) = verified.into_parts();
        Ok(Opened::Complete(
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
        for len in std::iter::once(record_len).chain(reserve_record_len) {
            if len > super::MAX_RECORD_BYTES {
                return Err(CodecError::LimitExceeded.into());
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

/// A locked journal and its authenticated history.
pub(crate) enum Opened<'key> {
    Complete(Journal<'key>, Vec<PlaintextRecord>),
    /// The last frame extends past the end of the file, as an append that
    /// was interrupted leaves it. Nothing has been written to the file.
    TornTail(TornJournal<'key>),
}

/// A locked journal whose last frame extends past the end of the file.
/// The suffix after the verified prefix is usually a torn final append, but
/// a damaged length field of an earlier frame looks the same and hides the
/// intact frames after it, so the suffix is saved before it is removed.
pub(crate) struct TornJournal<'key> {
    file: Box<dyn JournalFile>,
    name: String,
    tail: Vec<u8>,
    prefix: VerifiedPrefix<'key>,
}

impl std::fmt::Debug for TornJournal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TornJournal([REDACTED])")
    }
}

impl<'key> TornJournal<'key> {
    /// The authenticated records before the unverified suffix.
    pub(crate) fn records(&self) -> &[PlaintextRecord] {
        self.prefix.records()
    }

    /// Appends the unverified suffix, as ciphertext, to `<name>.torn` in
    /// `root`, the directory the journal was opened in, and syncs it; then
    /// truncates the journal to its verified prefix. Returns the journal,
    /// which appends after the prefix, its records and the `.torn` file name.
    /// On an error the journal is not returned, so nothing is appended.
    pub(crate) fn discard_tail(
        mut self,
        root: &dyn FileRoot,
    ) -> Result<(Journal<'key>, Vec<PlaintextRecord>, String), JournalError> {
        let torn = format!("{}.torn", self.name);
        let mut saved = match root.open_journal(&torn, JournalOpen::ReadWrite) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                root.open_journal(&torn, JournalOpen::CreateNew)
            }
            opened => opened,
        }
        .map_err(access)?;
        saved.seek(SeekFrom::End(0)).map_err(access)?;
        saved.write_all(&self.tail).map_err(access)?;
        saved.sync_all().map_err(access)?;
        root.sync_all().map_err(access)?;
        let len = self.prefix.verified_bytes();
        self.file.set_len(len as u64).map_err(access)?;
        self.file
            .seek(SeekFrom::Start(len as u64))
            .map_err(access)?;
        self.file.sync_all().map_err(access)?;
        let (writer, records) = self.prefix.into_parts();
        Ok((
            Journal {
                file: self.file,
                writer,
                permission: AppendPermission::Ready { committed_len: len },
            },
            records,
            torn,
        ))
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
        let keys = PassphraseKeys::new(Zeroizing::new(passphrase.to_vec()))?;
        Self::create_session(root, id, workspace, &keys, &[])
    }

    /// Creates the session transcript `<id>.jsonl.ottoenc` with a new salt,
    /// seeded with `records` before it is published, so a crash cannot expose
    /// an incomplete Pi bootstrap.
    pub(crate) fn create_session(
        root: &dyn FileRoot,
        id: &str,
        workspace: &str,
        keys: &PassphraseKeys,
        records: &[Vec<u8>],
    ) -> Result<Self, JournalError> {
        let (name, ctx, kind) = passphrase_identity(id, workspace)?;
        if kind != PassphraseKind::Session {
            return Err(JournalError::InvalidIdentity);
        }
        Self::create_encrypted(root, &name, records, || {
            let prefix = PassphrasePrefix::generate()?;
            let key = keys.key(&prefix, ctx.session_id())?;
            Ok(Writer::with_key(
                WriterKey::Derived(key),
                FilePrefix::Passphrase(prefix),
                ctx,
            ))
        })
    }

    /// Creates the sub-agent transcript `<stem>.jsonl.ottoenc`, where `stem`
    /// is `<task>-<child id>`, keyed from the session transcript `parent_name`
    /// in `parent_root`. Only the parent's container prefix is read. Seeded
    /// with `records` before it is published, as [`Self::create_session`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_child(
        root: &dyn FileRoot,
        stem: &str,
        workspace: &str,
        keys: &PassphraseKeys,
        parent_root: &dyn FileRoot,
        parent_name: &str,
        records: &[Vec<u8>],
    ) -> Result<Self, JournalError> {
        let (name, ctx, kind) = passphrase_identity(stem, workspace)?;
        if kind != PassphraseKind::Child {
            return Err(JournalError::InvalidIdentity);
        }
        let parent = read_prefix(parent_root, parent_name, PassphraseKind::Session)?;
        Self::create_encrypted(root, &name, records, || {
            let prefix = parent.child()?;
            let key = keys.key(&prefix, ctx.session_id())?;
            Ok(Writer::with_key(
                WriterKey::Derived(key),
                FilePrefix::Passphrase(prefix),
                ctx,
            ))
        })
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
        let keys = PassphraseKeys::new(Zeroizing::new(passphrase.to_vec()))?;
        match Self::open_with_keys(root, id, workspace, &keys, &|_, _| true)? {
            Opened::Complete(journal, records) => Ok((journal, records)),
            Opened::TornTail(_) => Err(JournalError::Incomplete),
        }
    }

    /// Opens and locks the session or sub-agent transcript `<stem>.jsonl.ottoenc`.
    /// Under the lock, before anything is authenticated or changed, `check`
    /// receives the file's metadata and contents; when it returns false the
    /// open fails with [`JournalError::Changed`]. A transcript whose last frame
    /// extends past EOF opens as [`Opened::TornTail`], which appends only
    /// after [`TornJournal::discard_tail`].
    pub(crate) fn open_with_keys(
        root: &dyn FileRoot,
        stem: &str,
        workspace: &str,
        keys: &PassphraseKeys,
        check: OpenCheck<'_>,
    ) -> Result<Opened<'static>, JournalError> {
        let (name, ctx, kind) = passphrase_identity(stem, workspace)?;
        Self::open_encrypted(root, &name, check, |input| {
            authenticate(input, kind, &ctx, keys)
        })
    }

    /// Reads and authenticates `<stem>.jsonl.ottoenc` without locking it and
    /// without an append handle, so a transcript another handle holds open
    /// can still be read. A frame at the end that extends past EOF, such as
    /// one a writer is appending, is left out, as a plaintext reader leaves
    /// out an incomplete last line.
    pub(crate) fn read_with_keys(
        root: &dyn FileRoot,
        stem: &str,
        workspace: &str,
        keys: &PassphraseKeys,
    ) -> Result<Vec<PlaintextRecord>, JournalError> {
        let (name, _, _) = passphrase_identity(stem, workspace)?;
        let mut file = root
            .open_journal(&name, JournalOpen::ReadOnly)
            .map_err(access)?;
        let ciphertext = read_container(file.as_mut())?;
        decode_passphrase_bytes(&ciphertext, stem, workspace, keys)
    }
}

/// Authenticates `bytes`, the contents of `<stem>.jsonl.ottoenc` as the caller
/// read them. A frame still being appended at the end is left out, as a
/// plaintext reader leaves out an incomplete last line; any other damage
/// fails. Takes no lock and opens no file.
pub(crate) fn decode_passphrase_bytes(
    bytes: &[u8],
    stem: &str,
    workspace: &str,
    keys: &PassphraseKeys,
) -> Result<Vec<PlaintextRecord>, JournalError> {
    if bytes.len() > super::MAX_CONTAINER_BYTES {
        return Err(JournalError::TooLarge);
    }
    let (_, ctx, kind) = passphrase_identity(stem, workspace)?;
    Ok(match authenticate(bytes, kind, &ctx, keys)? {
        Verification::Complete(verified) => verified.into_parts().1,
        Verification::IncompleteTail(prefix) => prefix.into_records(),
    })
}

/// The file name, attribution and container kind of `<stem>.jsonl.ottoenc`:
/// a session transcript when `stem` is a session ID, a sub-agent transcript
/// when it is `<task>-<session ID>`. The task part is 1 to 128 bytes of
/// `[A-Za-z0-9_-]`.
fn passphrase_identity(
    stem: &str,
    workspace: &str,
) -> Result<(String, Context, PassphraseKind), JournalError> {
    let (id, kind) = if crate::is_session_id(stem) {
        (stem, PassphraseKind::Session)
    } else {
        let (task, id) = stem.rsplit_once('-').ok_or(JournalError::InvalidIdentity)?;
        if task.is_empty()
            || task.len() > 128
            || !task
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            || !crate::is_session_id(id)
        {
            return Err(JournalError::InvalidIdentity);
        }
        (id, PassphraseKind::Child)
    };
    Ok((
        format!("{stem}{PASSPHRASE_SUFFIX}"),
        Context::new(id, workspace, StreamPurpose::Transcript)?,
        kind,
    ))
}

fn authenticate(
    input: &[u8],
    kind: PassphraseKind,
    ctx: &Context,
    keys: &PassphraseKeys,
) -> Result<Verification<'static>, CodecError> {
    let prefix = PassphrasePrefix::parse(input, kind)?;
    let key = keys.key(&prefix, ctx.session_id())?;
    verify_with_key(
        WriterKey::Derived(key),
        FilePrefix::Passphrase(prefix),
        ctx,
        input,
    )
}

/// The container prefix of `name` in `root`, read without a lock.
fn read_prefix(
    root: &dyn FileRoot,
    name: &str,
    kind: PassphraseKind,
) -> Result<PassphrasePrefix, JournalError> {
    let mut file = root
        .open_journal(name, JournalOpen::ReadOnly)
        .map_err(access)?;
    let mut prefix = [0; PASSPHRASE_PREFIX_BYTES];
    file.read_exact(&mut prefix).map_err(access)?;
    Ok(PassphrasePrefix::parse(&prefix, kind)?)
}
