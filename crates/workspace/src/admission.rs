//! Canonical workspace admission shared by multi-workspace hosts and delivery.
//!
//! Admission never grants a path because a model requested it. Callers supply
//! only human-configured canonical roots and trusted project paths; this module
//! canonicalizes the requested directory before component-aware containment
//! checks so symlink escapes and lookalike prefixes are rejected.

use std::path::{Path, PathBuf};

use otto_fs::canonical_directory;

/// Why a requested workspace path was rejected.
#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    /// The path does not resolve to an existing directory.
    Invalid,
    /// A real directory, but outside every admitted root.
    NotAdmitted,
}

/// Canonicalizes `requested` and admits it when it is `startup` or a
/// descendant of one configured root or trusted project. `requested` must be
/// absolute; it is never resolved relative to Otto's process directory.
pub fn admit_workspace(
    requested: &str,
    startup: &Path,
    roots: &[PathBuf],
    trusted: &[PathBuf],
) -> Result<PathBuf, Admission> {
    if !Path::new(requested).is_absolute() {
        return Err(Admission::Invalid);
    }
    let canonical = canonical_directory(Path::new(requested)).map_err(|_| Admission::Invalid)?;
    if canonical == startup
        || roots.iter().any(|root| canonical.starts_with(root))
        || trusted
            .iter()
            .any(|directory| canonical.starts_with(directory))
    {
        Ok(canonical)
    } else {
        Err(Admission::NotAdmitted)
    }
}

/// Canonicalizes configured workspace roots at startup.
pub fn canonicalize_workspace_roots(raw_roots: &[String]) -> Result<Vec<PathBuf>, String> {
    raw_roots
        .iter()
        .map(|root| {
            canonical_directory(Path::new(root))
                .map_err(|error| format!("[server] workspace_roots: \"{root}\": {error}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admits_only_canonical_descendants_of_human_roots() {
        let temp_dir = tempfile::tempdir().unwrap();
        let startup = temp_dir.path().join("startup");
        let root = temp_dir.path().join("root");
        let child = root.join("child");
        let sibling = temp_dir.path().join("root-other");
        for path in [&startup, &root, &child, &sibling] {
            std::fs::create_dir_all(path).unwrap();
        }
        let startup = std::fs::canonicalize(startup).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        assert_eq!(
            admit_workspace(
                &child.to_string_lossy(),
                &startup,
                std::slice::from_ref(&root),
                &[]
            )
            .unwrap(),
            std::fs::canonicalize(child).unwrap()
        );
        assert_eq!(
            admit_workspace(&sibling.to_string_lossy(), &startup, &[root], &[]),
            Err(Admission::NotAdmitted)
        );
    }

    #[test]
    fn rejects_relative_and_symlink_escape_requests() {
        let temp_dir = tempfile::tempdir().unwrap();
        let startup = temp_dir.path().join("startup");
        let root = temp_dir.path().join("root");
        let outside = temp_dir.path().join("outside");
        std::fs::create_dir_all(&startup).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
        let startup = std::fs::canonicalize(startup).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        assert_eq!(
            admit_workspace("relative", &startup, std::slice::from_ref(&root), &[]),
            Err(Admission::Invalid)
        );
        #[cfg(unix)]
        assert_eq!(
            admit_workspace(
                &root.join("escape").to_string_lossy(),
                &startup,
                &[root],
                &[]
            ),
            Err(Admission::NotAdmitted)
        );
    }

    #[test]
    fn workspace_roots_are_canonicalized_in_order() {
        let temp_dir = tempfile::tempdir().unwrap();
        let first = temp_dir.path().join("first");
        let second = temp_dir.path().join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        std::os::unix::fs::symlink("second", temp_dir.path().join("alias")).unwrap();
        let raw = [
            first.to_string_lossy().into_owned(),
            temp_dir.path().join("alias").to_string_lossy().into_owned(),
        ];
        assert_eq!(
            canonicalize_workspace_roots(&raw).unwrap(),
            vec![
                std::fs::canonicalize(&first).unwrap(),
                std::fs::canonicalize(&second).unwrap()
            ]
        );
        assert_eq!(
            canonicalize_workspace_roots(&[]).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn a_missing_workspace_root_names_the_root_and_the_error() {
        let temp_dir = tempfile::tempdir().unwrap();
        let missing = temp_dir
            .path()
            .join("missing")
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            canonicalize_workspace_roots(std::slice::from_ref(&missing)),
            Err(format!(
                "[server] workspace_roots: \"{missing}\": {}",
                std::io::Error::from_raw_os_error(libc::ENOENT)
            ))
        );
    }
}
