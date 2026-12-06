//! Generated Markdown for people browsing project memory. Never an input to recall.
use std::collections::BTreeMap;
use std::fmt::Write;
use std::io::ErrorKind;

use chrono::Utc;
use otto_platform::fsops::{self, Dir, PosixPublish, Publish, PublishMode};
use sha2::{Digest, Sha256};

use super::{FileStore, Result, Scope, Snapshot, unavailable};
use crate::memory::{NAMESPACE_WORKSPACE, Record};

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

fn markdown(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if matches!(
            ch,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&' | '|' | '~' | '#'
        ) {
            out.push('\\');
        }
        out.push(if ch.is_control() { ' ' } else { ch });
    }
    out
}

fn render(records: &[&Record]) -> String {
    let mut groups = BTreeMap::new();
    for &record in records {
        let topic = record.labels.first().unwrap_or(&record.kind);
        groups.entry(topic).or_insert_with(Vec::new).push(record);
    }
    let mut text = "# Project memory\n\nGenerated from the linked record files.\n".to_string();
    for (topic, records) in groups {
        writeln!(text, "\n## {}\n", markdown(topic)).unwrap();
        for record in records {
            writeln!(
                text,
                "- {} ([record](../../records/{}.md))",
                markdown(&record.text),
                record.id
            )
            .unwrap();
            if !record.source.session_id.is_empty() {
                writeln!(
                    text,
                    "  Source: {} {}",
                    markdown(&record.source.session_id),
                    markdown(&record.source.message_ids.join(", "))
                )
                .unwrap();
            }
        }
    }
    text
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
        for record in &snapshot.records {
            if record.scope.namespace == NAMESPACE_WORKSPACE && record.effective(now) {
                projects
                    .entry(scope_directory(&record.scope.id))
                    .or_insert_with(Vec::new)
                    .push(record);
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
            let contents = render(&records);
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
