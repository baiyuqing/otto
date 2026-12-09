//! Local passphrase transcript startup. No session locator or plaintext fallback.

pub const ENV: &str = "OTTO_TRANSCRIPT_KEY";
pub(super) const SUFFIX: &str = otto_session::PASSPHRASE_TRANSCRIPT_SUFFIX;
pub(super) const UNSUPPORTED: &str = "encrypted transcripts require a local interactive session and an explicit encrypted path to resume";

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

#[cfg(feature = "env-encrypted-transcripts")]
mod io {
    use super::SUFFIX;
    use crate::run::*;
    use otto_core::session::ListResult;
    use otto_session::Store;
    use zeroize::Zeroizing;

    /// The workspace's encrypted transcript directory and the process
    /// passphrase, held until exit so in-session `/resume` can open another
    /// transcript. No `Debug` implementation and no accessor expose the key.
    pub(in crate::run) struct Transcripts {
        location: Location,
        workspace: String,
        key: Zeroizing<Vec<u8>>,
    }

    impl Transcripts {
        pub(in crate::run) fn new(
            location: Location,
            workspace: String,
            key: Zeroizing<Vec<u8>>,
        ) -> Self {
            Self {
                location,
                workspace,
                key,
            }
        }

        pub(in crate::run) fn create(
            &self,
            runtime: &Runtime,
        ) -> Result<SharedSession, &'static str> {
            self.location.create(&self.workspace, runtime, &self.key)
        }
    }

    impl otto::app::EncryptedTranscripts for Transcripts {
        fn open(&self, reference: &str) -> Result<SharedSession, String> {
            self.location
                .open(reference, &self.workspace, &self.key)
                .map_err(str::to_owned)
        }

        fn list(&self, limit: usize) -> Result<ListResult, String> {
            otto_session::list_passphrase_transcripts(&self.location.directory, limit)
                .map_err(|_| "cannot list encrypted transcripts".to_owned())
        }
    }

    pub(in crate::run) struct Location {
        directory: PathBuf,
        workspace_id: String,
    }

    impl Location {
        pub(in crate::run) fn resolve(root: &Path, workspace: &str) -> Result<Self, &'static str> {
            let identity = otto_session::workspace::read(Path::new(workspace))
                .ok()
                .flatten()
                .ok_or("cannot resolve encrypted transcript workspace identity")?;
            let directory = otto_session::session_directory(root, workspace)
                .map_err(|_| "cannot resolve encrypted transcript directory")?;
            Ok(Self {
                directory,
                workspace_id: identity.id,
            })
        }

        pub(in crate::run) fn open(
            &self,
            reference: &str,
            workspace: &str,
            key: &[u8],
        ) -> Result<SharedSession, &'static str> {
            let path = Path::new(reference);
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|_| "cannot resolve encrypted transcript path")?
                    .join(path)
            };
            let id = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(SUFFIX))
                .filter(|_| path.parent() == Some(self.directory.as_path()))
                .ok_or("encrypted transcript must be in the current workspace session directory")?;
            let store = Store::open_passphrase_transcript(&self.directory, id, &self.workspace_id, key)
                .map_err(|_| "cannot open encrypted transcript: incorrect passphrase, invalid transcript, or writer already active")?;
            otto::runtime::builder::validate_session_workspace(
                &store.header().workspace,
                workspace,
            )
            .map_err(|_| "encrypted transcript belongs to another workspace")?;
            Ok(SharedSession::new(Arc::new(store)))
        }

        pub(in crate::run) fn create(
            &self,
            workspace: &str,
            runtime: &Runtime,
            key: &[u8],
        ) -> Result<SharedSession, &'static str> {
            otto_platform::fsops::root::Root::open(Path::new("/"))
                .and_then(|root| {
                    root.mkdir_all(
                        self.directory.strip_prefix("/").unwrap_or(&self.directory),
                        nix::sys::stat::Mode::S_IRWXU,
                    )
                })
                .map_err(|_| "cannot create encrypted transcript directory")?;
            let header = Header {
                version: CURRENT_VERSION,
                id: otto_platform::random::random_id()
                    .map_err(|_| "cannot create encrypted transcript ID")?,
                workspace: workspace.into(),
                provider: runtime.provider_type.clone(),
                profile: runtime.model_selector.to_string(),
                model: runtime.model.clone(),
                created_at: chrono::Utc::now(),
            };
            Store::create_passphrase_transcript(&self.directory, header, &self.workspace_id, key)
                .map(|store| SharedSession::new(Arc::new(store)))
                .map_err(|_| "cannot create encrypted transcript")
        }
    }
}

#[cfg(feature = "env-encrypted-transcripts")]
pub(super) use io::{Location, Transcripts};
