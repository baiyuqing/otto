//! Irreversible, descriptor-confined session cleanup. Archive semantics stay separate.
use super::{
    list::{open_session_root_no_follow, open_workspace_session_directory_no_follow},
    prepared::validate_listed_candidate_path,
};
use otto_core::session::PiError;
use std::{fs::Metadata, path::Path};

/// Deletes a transcript whose caller holds its exclusive lock, with its
/// sidecars, sub-agent directory, lease directory and the `<file>.torn`
/// ciphertext an encrypted transcript's open saved. `suffix` is the
/// transcript suffix the path must have; `identity` returns the session ID
/// and recorded workspace of the locked transcript.
pub(crate) fn delete_open_file(
    root: &Path,
    workspace: &str,
    path: &Path,
    suffix: &str,
    metadata: &Metadata,
    identity: impl FnOnce(&str) -> Result<(String, String), PiError>,
) -> Result<(), PiError> {
    let (_, workspace, basename, _) =
        validate_listed_candidate_path(root, workspace, path, suffix)?;
    let root_dir = open_session_root_no_follow(root)?;
    let (directory, _) = open_workspace_session_directory_no_follow(&root_dir, root, &workspace)?
        .ok_or_else(|| PiError::invalid("session directory no longer exists"))?;
    let (directory, basename) = if let Some(basename) = basename.strip_prefix("archive/") {
        let archive = otto_fs::open_dir_at_no_follow(&directory, "archive").map_err(|error| {
            PiError::other(format!("open archive directory for deletion: {error}"))
        })?;
        (archive, basename.to_owned())
    } else {
        (directory, basename)
    };
    let (_, cwd) = identity(&path.to_string_lossy())?;
    if !otto_workspace::identity::owns_session(&workspace, &cwd)
        .map_err(crate::fsops::workspace_error)?
    {
        return Err(PiError::invalid(
            "session workspace does not match expected workspace",
        ));
    }
    let current = otto_fs::open_at_no_follow(&directory, &basename, libc::O_RDONLY)
        .and_then(|file| file.metadata())
        .map_err(|error| PiError::other(format!("verify session identity: {error}")))?;
    if otto_fs::file_identity(metadata) != otto_fs::file_identity(&current) {
        return Err(PiError::invalid(
            "session path identity changed before permanent delete",
        ));
    }
    let stem = basename
        .strip_suffix(suffix)
        .ok_or_else(|| PiError::invalid("session must be a transcript file"))?;
    let mut names = vec![stem.to_string()];
    for suffix in [
        "reminders.json",
        "inbox.json",
        "inputs.json",
        "followups.json",
        "turns.json",
        "events",
    ] {
        names.push(format!("{stem}.{suffix}"));
    }
    // The ciphertext an encrypted transcript's open removed as a torn frame.
    names.push(format!("{basename}.torn"));
    // Keep the locked journal as the retry anchor until every sidecar is gone.
    for name in &names {
        otto_fs::remove_tree_at_no_follow(&directory, name)
            .map_err(|error| PiError::other(format!("permanent delete {name}: {error}")))?;
    }
    otto_fs::unlink_at(&directory, &basename)
        .map_err(|error| PiError::other(format!("permanent delete journal: {error}")))?;
    let lease_name = format!("{stem}.lease");
    otto_fs::remove_tree_at_no_follow(&directory, &lease_name)
        .map_err(|error| PiError::other(format!("permanent delete lease: {error}")))?;
    names.push(lease_name);
    names.push(basename);
    otto_fs::sync_dir(&directory)
        .map_err(|error| PiError::other(format!("sync permanent delete: {error}")))?;
    for name in names {
        if otto_fs::exists_at_no_follow(&directory, &name)
            .map_err(|error| PiError::other(format!("verify permanent delete: {error}")))?
        {
            return Err(PiError::other(format!(
                "permanent delete incomplete: {name} remains"
            )));
        }
    }
    Ok(())
}
