//! Resolve all members of a family to the same claim and directory flock.
use super::*;

struct Layout<'a> {
    workspace: &'a Path,
    location: &'a Path,
    id: &'a str,
}

fn layout(mut path: &Path) -> Option<Layout<'_>> {
    if path.extension()?.to_str()? != "jsonl" {
        return None;
    }
    let mut stem = path.file_stem()?.to_str()?;
    while child_id(stem).is_some() {
        path = path.parent()?;
        stem = path.file_name()?.to_str()?;
    }
    let location = path.parent()?;
    let workspace = if location.file_name()? == "archive" {
        location.parent()?
    } else {
        location
    };
    (is_session_id(stem) && workspace_key(workspace.file_name()?.to_str()?)).then_some(Layout {
        workspace,
        location,
        id: stem,
    })
}

/// A direct opener may pass a basename, `..` or an ancestor alias. Resolve
/// the directory, never the journal itself (it need not exist yet).
fn journal_location(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let parent = absolute.parent().ok_or_else(uncertain)?;
    let Some(name) = absolute.file_name() else {
        return Err(uncertain());
    };
    match parent.canonicalize() {
        Ok(parent) => {
            let path = parent.join(name);
            // An alternate spelling on a case-insensitive volume must not
            // turn a managed session into a non-layout path and bypass its gate.
            let lower = PathBuf::from(path.to_string_lossy().to_ascii_lowercase());
            if layout(&lower).is_some() && layout(&path).is_none() {
                return Err(uncertain());
            }
            Ok(path)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(absolute),
        Err(e) => Err(e),
    }
}

pub(crate) fn writer_gate(path: &Path) -> io::Result<Option<fsops::Dir>> {
    let path = journal_location(path)?;
    let Some(layout) = layout(&path) else {
        return Ok(None);
    };
    let dir = fsops::open_dir_no_follow(layout.workspace)?;
    native::lock_dir(&dir, false)?;
    Ok(Some(dir))
}

pub(super) fn claimed(path: &Path) -> io::Result<bool> {
    let path = journal_location(path)?;
    let Some(layout) = layout(&path) else {
        return Ok(false);
    };
    let dir = fsops::open_dir_no_follow(layout.location)?;
    match stamp_at(&dir, &claim::name(layout.id)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub(super) fn family_expired(path: &Path, now: SystemTime) -> io::Result<bool> {
    expired(path, now, None, false)
}
pub(super) fn family_expired_for_write(path: &Path, now: SystemTime) -> io::Result<bool> {
    expired(path, now, None, true)
}
pub(super) fn family_expired_locked(
    path: &Path,
    now: SystemTime,
    locked: &std::fs::Metadata,
) -> io::Result<bool> {
    expired(path, now, Some(locked), true)
}
fn expired(
    path: &Path,
    now: SystemTime,
    locked: Option<&std::fs::Metadata>,
    writer: bool,
) -> io::Result<bool> {
    let path = journal_location(path)?;
    let (Some(l), Some(cutoff)) = (layout(&path), now.checked_sub(RETENTION)) else {
        return Ok(false);
    };
    // A workspace-exclusive collector is not evidence of a live writer.
    // Shared directory locks nest with lease acquisition; never wait while
    // holding the caller's journal flock. The cheap recent-journal check
    // avoids enumerating the workspace on each ordinary list row.
    let gate = fsops::open_dir_no_follow(l.workspace)?;
    native::lock_dir(&gate, false)?;
    if std::fs::symlink_metadata(&path)
        .is_ok_and(|meta| meta.is_file() && meta.modified().is_ok_and(|t| t > cutoff))
    {
        return Ok(false);
    }
    let root = fsops::open_dir_no_follow(l.workspace.parent().ok_or_else(uncertain)?)?;
    let key = l
        .workspace
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(uncertain)?;
    let workspace = Workspace::open(&root, key)?;
    let archived = l.workspace != l.location;
    if workspace.other_has_family(archived, l.id) {
        return Ok(false);
    }
    let Some((dir, entries)) = workspace.location(archived) else {
        return Ok(false);
    };
    let live = l.workspace.join(format!("{}.jsonl", l.id));
    let candidate = Candidate {
        dir,
        id: l.id,
        live_journal: &live,
        cutoff,
    };
    let Ok(family) = candidate.scan(entries) else {
        return Ok(false);
    };
    let mut locks = Vec::new();
    match lock_journals(dir, &family, l.id, &live, None, false, locked, &mut locks) {
        Ok(()) => Ok(candidate.scan(&names(dir)?).is_ok_and(|f| f == family)),
        Err(e) if writer && e.kind() == io::ErrorKind::WouldBlock => Err(e),
        Err(_) => Ok(false),
    }
}
