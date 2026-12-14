//! Local passphrase transcript startup: the passphrase is read once and
//! handed to the passphrase session repository. No plaintext fallback.

pub const ENV: &str = "OTTO_TRANSCRIPT_KEY";
pub(super) const SUFFIX: &str = otto_session::PASSPHRASE_TRANSCRIPT_SUFFIX;
pub(super) const UNSUPPORTED: &str = "encrypted transcripts are unavailable for serve, ACP, remote attach and subcommands\n\
    hint: Retry the same command with `env -u OTTO_TRANSCRIPT_KEY otto ...`, replacing `...` with your original arguments. This only affects that invocation.";

/// Consumes the passphrase before Otto captures the environment. Call only at
/// the real binary entry point, before starting threads or children.
#[cfg(feature = "env-encrypted-transcripts")]
/// # Safety
/// No other thread may access the process environment.
#[allow(unsafe_code)] // Called only before the runtime or any other thread starts.
pub unsafe fn take() -> Option<zeroize::Zeroizing<Vec<u8>>> {
    use std::os::unix::ffi::OsStringExt;

    let value = std::env::var_os(ENV)?;
    // SAFETY: The caller guarantees single-threaded startup.
    unsafe { std::env::remove_var(ENV) };
    Some(zeroize::Zeroizing::new(value.into_vec()))
}

/// The process storage with the passphrase session repository of
/// `workspace` in place of the POSIX one. The repository keeps the passphrase
/// until the process exits, so in-session `/resume`, `/new` and `/archive`
/// use it; no `Debug` implementation or accessor exposes it.
#[cfg(feature = "env-encrypted-transcripts")]
pub(super) fn storage(
    workspace: &str,
    key: zeroize::Zeroizing<Vec<u8>>,
) -> Result<otto_assembly::storage::Storage, &'static str> {
    let repository = otto_session::PassphraseSessionRepository::new(workspace, key)
        .map_err(|_| "cannot resolve encrypted transcript workspace identity")?;
    Ok(otto_assembly::storage::Storage::with_sessions(
        std::sync::Arc::new(repository),
    ))
}
