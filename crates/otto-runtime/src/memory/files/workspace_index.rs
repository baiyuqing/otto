//! The generated `workspaces/<dir>/MEMORY.md` of each workspace scope. It lists
//! the records of [`project_set`]. Automatic recall sends the same text to the
//! model (the first records of it when the recall token budget is smaller), so
//! hand edits to the file are overwritten and never read back.
use std::collections::BTreeMap;
use std::io::ErrorKind;

use chrono::Utc;
use otto_platform::fsops::{self, Dir, PosixPublish, Publish, PublishMode};
use sha2::{Digest, Sha256};

use super::recall_select::{project_set, project_text};
use super::{FileStore, Result, Scope, Snapshot, unavailable};
use crate::memory::NAMESPACE_WORKSPACE;

const INDEX: &str = "MEMORY.md";

pub(crate) fn scope_directory(id: &str) -> String {
    if !id.is_empty()
        && id.len() <= 128
        && !id.starts_with("scope-")
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return id.to_owned();
    }
    format!(
        "scope-{}",
        otto_platform::hex::to_hex(&Sha256::digest(id.as_bytes()))
    )
}

/// The path of a workspace scope's index file as shown to people and the model.
pub(crate) fn project_display_path(scope_id: &str) -> String {
    format!(
        "~/.otto/memory/workspaces/{}/MEMORY.md",
        scope_directory(scope_id)
    )
}

fn child_dir(parent: &Dir, name: &str) -> Result<Dir> {
    match fsops::mkdir_at(parent, name, 0o700) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(unavailable(e)),
        _ => {}
    }
    fsops::open_dir_at_no_follow(parent, name).map_err(unavailable)
}

fn clear(dir: &Dir) -> Result<bool> {
    match fsops::unlink_at(dir, INDEX) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(unavailable(e)),
    }
}

impl FileStore {
    fn indexes_dir(&self) -> Result<Dir> {
        let root = fsops::open_dir_no_follow(self.root()).map_err(unavailable)?;
        child_dir(&root, "workspaces")
    }

    pub(super) fn invalidate_workspace_index(&self, scope: &Scope) -> Result<()> {
        if scope.namespace == NAMESPACE_WORKSPACE {
            let dir = child_dir(&self.indexes_dir()?, &scope_directory(&scope.id))?;
            clear(&dir)?;
        }
        Ok(())
    }

    pub(super) fn refresh_workspace_indexes(&self, snapshot: &Snapshot) -> Result<bool> {
        let mut written = false;
        let mut projects = BTreeMap::new();
        let now = Utc::now();
        let scopes: std::collections::BTreeSet<&Scope> = snapshot
            .records
            .iter()
            .map(|record| &record.scope)
            .filter(|scope| scope.namespace == NAMESPACE_WORKSPACE)
            .collect();
        for scope in scopes {
            let records = project_set(snapshot, scope, now);
            if !records.is_empty() {
                projects.insert(scope_directory(&scope.id), records);
            }
        }
        let root = self.indexes_dir()?;
        for name in fsops::read_directory_names(&root, usize::MAX).map_err(unavailable)? {
            if !projects.contains_key(&name)
                && name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && let Ok(dir) = fsops::open_dir_at_no_follow(&root, &name)
            {
                written |= clear(&dir)?;
            }
        }
        for (name, records) in projects {
            let dir = child_dir(&root, &name)?;
            let contents = project_text(&records);
            if let Ok(file) =
                fsops::open_at_no_follow(&dir, INDEX, libc::O_RDONLY | libc::O_NONBLOCK)
                && file
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == contents.len() as u64)
            {
                use std::io::Read;
                let mut previous = Vec::new();
                if file
                    .take(contents.len() as u64 + 1)
                    .read_to_end(&mut previous)
                    .is_ok()
                    && previous == contents.as_bytes()
                {
                    continue;
                }
            }
            let temp = format!(
                ".index-{}.tmp",
                otto_platform::random::random_hex::<8>().map_err(unavailable)?
            );
            fsops::publish_file(
                &dir,
                &Publish {
                    name: INDEX,
                    temp: &temp,
                    permissions: 0o600,
                    mode: PublishMode::Replace,
                },
                contents.as_bytes(),
                &PosixPublish,
            )
            .map_err(unavailable)?;
            written = true;
        }
        Ok(written)
    }
}
