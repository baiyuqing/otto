//! Directories the host prepares for a plugin memory source.
//!
//! The sandbox keeps `<workspace>/.otto` read-only, so the plugin cannot create
//! it. The host creates the directories with pinned, no-follow operations and
//! refuses a symbolic link in place of either component.

use nix::sys::stat::Mode;
use otto_fs::root::{Root, is_dir};
use std::{
    io,
    path::{Path, PathBuf},
};

/// Why a directory could not be prepared.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// A component exists and is a symbolic link or not a directory.
    Refused,
    /// Any other filesystem error.
    Io,
}

/// Opens `name` below `parent`, creating it at mode 0700 when missing. A
/// symbolic link or a non-directory is refused and never followed.
fn open_or_create(parent: &Root, name: &str) -> Result<Root, Failure> {
    match parent.lstat(Path::new(name)) {
        Ok(stat) if !is_dir(&stat) => return Err(Failure::Refused),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(Failure::Io),
    }
    parent
        .create_child_directory(name, Mode::from_bits_truncate(0o700))
        .map_err(|error| match error.raw_os_error() {
            // `O_NOFOLLOW` reports a link swapped in after the check.
            Some(code)
                if code == nix::errno::Errno::ELOOP as i32
                    || code == nix::errno::Errno::ENOTDIR as i32 =>
            {
                Failure::Refused
            }
            _ => Failure::Io,
        })
}

/// Creates `<base>/.otto/memory` when missing and returns it pinned.
fn ensure_dot_otto_memory(base: &Path) -> Result<Root, Failure> {
    let base = Root::open(base).map_err(|_| Failure::Io)?;
    let dot_otto = open_or_create(&base, ".otto")?;
    open_or_create(&dot_otto, "memory")
}

/// Creates `<workspace>/.otto/memory` when missing.
pub(super) fn ensure_workspace_memory(workspace: &Path) -> Result<(), Failure> {
    ensure_dot_otto_memory(workspace).map(drop)
}

/// Creates `<home>/.otto/memory` when missing and returns its physical path,
/// the one directory the memory command may write outside the workspace.
///
/// `home` is resolved once. The two components below it are then created or
/// verified with no-follow operations, and the result is built from the
/// resolved `home` without a second path-based resolution, so a link swapped
/// in afterwards cannot redirect the returned path through this function.
pub(super) fn user_memory_directory(home: &Path) -> Result<PathBuf, Failure> {
    let home = std::fs::canonicalize(home).map_err(|_| Failure::Io)?;
    ensure_dot_otto_memory(&home)?;
    Ok(home.join(".otto").join("memory"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn temp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = std::fs::canonicalize(dir.path()).expect("canonical");
        (dir, path)
    }

    #[test]
    fn creates_both_levels_at_mode_0700() {
        let (_guard, base) = temp();
        ensure_workspace_memory(&base).expect("create");
        for leaf in [".otto", ".otto/memory"] {
            let mode = std::fs::metadata(base.join(leaf))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "{leaf} grants group or other access");
            assert_eq!(mode & 0o700, 0o700, "{leaf} is not owner-accessible");
        }
        ensure_workspace_memory(&base).expect("second call keeps the directories");
    }

    #[test]
    fn a_symlinked_dot_otto_is_refused_and_nothing_is_created_through_it() {
        let (_guard, base) = temp();
        let (_target_guard, target) = temp();
        symlink(&target, base.join(".otto")).unwrap();
        assert_eq!(ensure_workspace_memory(&base), Err(Failure::Refused));
        assert!(!target.join("memory").exists());
    }

    #[test]
    fn a_symlinked_memory_directory_is_refused() {
        let (_guard, base) = temp();
        let (_target_guard, target) = temp();
        std::fs::create_dir(base.join(".otto")).unwrap();
        symlink(&target, base.join(".otto/memory")).unwrap();
        assert_eq!(ensure_workspace_memory(&base), Err(Failure::Refused));
    }

    #[test]
    fn a_file_in_place_of_a_directory_is_refused() {
        let (_guard, base) = temp();
        std::fs::write(base.join(".otto"), b"x").unwrap();
        assert_eq!(ensure_workspace_memory(&base), Err(Failure::Refused));
    }

    #[test]
    fn the_user_directory_is_returned_as_a_physical_path() {
        let (_guard, base) = temp();
        let path = user_memory_directory(&base).expect("create");
        assert_eq!(path, base.join(".otto/memory"));
        let (_link_guard, link_base) = temp();
        symlink(&base, link_base.join("home")).unwrap();
        assert_eq!(
            user_memory_directory(&link_base.join("home")).unwrap(),
            path,
            "a symlinked home resolves to the physical directory"
        );
    }

    #[test]
    fn a_symlinked_user_directory_is_refused() {
        let (_guard, home) = temp();
        let (_target_guard, target) = temp();
        std::fs::create_dir(home.join(".otto")).unwrap();
        symlink(&target, home.join(".otto/memory")).unwrap();
        assert_eq!(user_memory_directory(&home), Err(Failure::Refused));
    }
}
