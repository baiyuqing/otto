//! Expiry of workspace-keyed session families. Collection and lease transitions
//! coordinate through a workspace directory flock. Managed deletion publishes a
//! synced identity manifest before unlinking; recovery never takes over a writer.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use otto_transcript::decode_pi_header;

use crate::{
    event_log::naming::parse_segment_name, fsops, is_session_id, store::validate_pi_header,
};

pub(crate) mod admission;
pub(crate) use admission::admit;
mod claim;
mod eligibility;
pub(crate) use eligibility::writer_gate;
use eligibility::{claimed, family_expired, family_expired_for_write, family_expired_locked};
mod native;
use native::{Kind, Stamp, remove_empty_directory, stamp_at, stamp_dir, stamp_file};

#[cfg(test)]
mod claim_tests;
#[cfg(test)]
mod eligibility_tests;
#[cfg(test)]
mod family_tests;
#[cfg(test)]
mod tests;

const MAX_ENTRIES: usize = 10_000;
const MAX_FAMILY_ENTRIES: usize = 4096;
const MAX_CHILD_DEPTH: usize = 8;
const MAX_HEADER_BYTES: u64 = 64 * 1024;
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const SIDECARS: &[&str] = &[
    ".reminders.json",
    ".inbox.json",
    ".inputs.json",
    ".followups.json",
    ".turns.json",
];

/// Outcome counts for one retention pass. Contains no session paths or contents.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExpiryReport {
    /// Families removed and synced.
    pub expired: usize,
    /// Recent, busy, changed, unsupported, or unreadable candidates. An
    /// unscannable workspace also counts once here, without inspecting its families.
    pub skipped: usize,
    /// Families whose removal started but did not complete or sync successfully.
    pub failed: usize,
}

/// Expires inactive session families under an Otto session `root`.
///
/// Checks live and archived journals in workspace-key directories. A family
/// must have been idle for at least seven days as measured by the latest
/// modification time of its recognized files and private directories. Journals
/// are locked with the normal writer flock, without waiting; the full family is
/// revalidated before any unlink. There is no recursive, wildcard deletion.
///
/// A missing root is a no-op; failure to open or enumerate an existing root is
/// returned. Candidate errors are counted in the report, and the scan continues.
/// Unreleased or ambiguous leases, orphaned/split layouts, unknown
/// family members, symlinks, hard-linked files, and over-limit trees are left
/// alone. Journal headers, not transcript bodies, are checked for identity;
/// moved trees with unresolvable child links and legacy filenames are skipped.
///
/// Use only on a trusted session root with stable ancestors and cooperating
/// writers. Advisory locks do not exclude unrelated programs or sidecar writers
/// that don't hold a journal lock; revalidation narrows but cannot eliminate
/// their race with unlink. Deletion isn't transactional: an I/O failure or crash
/// may leave a partially removed family. Call from a blocking-I/O context.
pub fn expire_session_families(root: &Path, now: SystemTime) -> io::Result<ExpiryReport> {
    let mut report = ExpiryReport::default();
    let Some(cutoff) = now.checked_sub(RETENTION) else {
        return Ok(report);
    };
    // A trailing separator or `/.` can otherwise make the final symlink
    // an intermediate component before the kernel applies O_NOFOLLOW.
    let root: PathBuf = root.components().collect();
    let root_dir = match fsops::open_dir_no_follow(&root) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(report),
        Err(error) => return Err(error),
    };
    let root_stamp = stamp_dir(&root_dir)?;
    for key in names(&root_dir)?.iter().filter(|key| workspace_key(key)) {
        let Ok(workspace) = Workspace::open(&root_dir, key) else {
            report.skipped += 1;
            continue;
        };
        for archived in [false, true] {
            let Some((dir, initial_names)) = workspace.location(archived) else {
                continue;
            };
            for id in initial_names
                .iter()
                .filter_map(|name| {
                    name.strip_suffix(".jsonl")
                        .or_else(|| name.strip_suffix(claim::EXT))
                })
                .filter(|id| is_session_id(id))
                .collect::<std::collections::BTreeSet<_>>()
            {
                let check_location = || {
                    let current_root = fsops::open_dir_no_follow(&root)?;
                    unchanged(stamp_dir(&current_root)?.same_identity(root_stamp))?;
                    let current = Workspace::open(&current_root, key)?;
                    unchanged(current.same_identity(&workspace)?)?;
                    unchanged(!current.other_has_family(archived, id))?;
                    let (_, current_names) = current.location(archived).ok_or_else(uncertain)?;
                    Ok::<_, io::Error>(current_names.clone())
                };
                let live_journal = root.join(key).join(format!("{id}.jsonl"));
                let candidate = Candidate {
                    dir,
                    id,
                    live_journal: &live_journal,
                    cutoff,
                };
                let result = (|| {
                    let gate = fsops::open_dir_at_no_follow(&root_dir, key)?;
                    native::lock_dir(&gate, true)?;
                    let entries = check_location()?;
                    if entries.contains(&claim::name(id)) {
                        return Ok((gate, None));
                    }
                    let family = candidate.scan(&entries)?;
                    let locks = candidate.lock(&family)?;
                    let current_names = check_location()?;
                    unchanged(candidate.scan(&current_names)? == family)?;
                    Ok::<_, io::Error>((gate, Some((family, locks))))
                })();
                match result {
                    Err(_) => report.skipped += 1,
                    Ok((_gate, state)) => match match state {
                        Some((family, _locks)) if family.managed() => {
                            claim::publish(dir, id, &family)
                                .and_then(|()| family.remove(dir))
                                .and_then(|()| claim::finish(dir, id))
                        }
                        Some((family, _locks)) => family.remove(dir),
                        None => claim::recover(dir, id, &live_journal),
                    } {
                        Ok(()) => report.expired += 1,
                        Err(_) => report.failed += 1,
                    },
                }
            }
        }
    }
    Ok(report)
}

struct Workspace {
    active: (fsops::Dir, Vec<String>),
    archive: Option<(fsops::Dir, Vec<String>)>,
}

impl Workspace {
    fn open(root: &fsops::Dir, key: &str) -> io::Result<Self> {
        let dir = fsops::open_dir_at_no_follow(root, key)?;
        let device = stamp_dir(root)?.device;
        unchanged(stamp_dir(&dir)?.device == device)?;
        let archive = match fsops::open_dir_at_no_follow(&dir, "archive") {
            Ok(archive) => {
                unchanged(stamp_dir(&archive)?.device == device)?;
                let entries = names(&archive)?;
                Some((archive, entries))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let entries = names(&dir)?;
        Ok(Self {
            active: (dir, entries),
            archive,
        })
    }

    fn location(&self, archived: bool) -> Option<(&fsops::Dir, &Vec<String>)> {
        if archived {
            self.archive.as_ref().map(|(dir, entries)| (dir, entries))
        } else {
            Some((&self.active.0, &self.active.1))
        }
    }

    fn other_has_family(&self, archived: bool, id: &str) -> bool {
        self.location(!archived)
            .is_some_and(|(_, entries)| entries.iter().any(|name| suffix(name, id).is_some()))
    }

    fn same_identity(&self, other: &Self) -> io::Result<bool> {
        Ok(
            stamp_dir(&self.active.0)?.same_identity(stamp_dir(&other.active.0)?)
                && match (&self.archive, &other.archive) {
                    (None, None) => true,
                    (Some((left, _)), Some((right, _))) => {
                        stamp_dir(left)?.same_identity(stamp_dir(right)?)
                    }
                    _ => false,
                },
        )
    }
}

struct Candidate<'a> {
    dir: &'a fsops::Dir,
    id: &'a str,
    live_journal: &'a Path,
    cutoff: SystemTime,
}

impl Candidate<'_> {
    fn scan(&self, entries: &[String]) -> io::Result<Family> {
        let mut budget = Budget {
            left: MAX_FAMILY_ENTRIES,
            cutoff: self.cutoff,
            device: stamp_dir(self.dir)?.device,
        };
        scan_family(self.dir, entries, self.id, 0, &mut budget)
    }

    fn lock(&self, family: &Family) -> io::Result<Vec<File>> {
        let mut locks = Vec::new();
        lock_journals(
            self.dir,
            family,
            self.id,
            self.live_journal,
            None,
            true,
            None,
            &mut locks,
        )?;
        Ok(locks)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Family(Vec<Member>);

#[derive(Debug, Eq, PartialEq)]
struct Member {
    name: String,
    stamp: Stamp,
    contents: Contents,
}

#[derive(Debug, Eq, PartialEq)]
enum Contents {
    Lease(Vec<Member>),
    Journal,
    File,
    Events(Vec<Member>),
    Children(Vec<Family>),
}

struct Budget {
    left: usize,
    cutoff: SystemTime,
    device: u64,
}

impl Budget {
    fn inspect(&mut self, dir: &fsops::Dir, name: &str, kind: Kind) -> io::Result<Stamp> {
        self.left = self.left.checked_sub(1).ok_or_else(uncertain)?;
        let stamp = stamp_at(dir, name)?;
        unchanged(
            stamp.kind == kind && stamp.device == self.device && stamp.modified <= self.cutoff,
        )?;
        unchanged(kind != Kind::File || stamp.links == 1)?;
        Ok(stamp)
    }
}

fn scan_family(
    dir: &fsops::Dir,
    entries: &[String],
    stem: &str,
    depth: usize,
    budget: &mut Budget,
) -> io::Result<Family> {
    let mut members = Vec::new();
    let mut journal = None;
    for name in entries {
        let Some(ext) = suffix(name, stem) else {
            continue;
        };
        // Case aliases can refer to the same file on a case-insensitive volume.
        unchanged(name.starts_with(stem))?;
        let (stamp, contents) = match ext {
            ".jsonl" => (budget.inspect(dir, name, Kind::File)?, Contents::Journal),
            ext if SIDECARS.contains(&ext) => {
                (budget.inspect(dir, name, Kind::File)?, Contents::File)
            }
            ".lease" => {
                let stamp = budget.inspect(dir, name, Kind::Directory)?;
                let sub = open_checked_dir(dir, name, stamp)?;
                let mut files = Vec::new();
                for name in names(&sub)? {
                    files.push(Member {
                        stamp: budget.inspect(&sub, &name, Kind::File)?,
                        name,
                        contents: Contents::File,
                    });
                }
                crate::lease::retention_released(&sub, files.iter().map(|m| m.name.as_str()))?;
                (stamp, Contents::Lease(files))
            }
            ".events" | "" => {
                let stamp = budget.inspect(dir, name, Kind::Directory)?;
                let child = open_checked_dir(dir, name, stamp)?;
                let entries = names(&child)?;
                let contents = if ext == ".events" {
                    let mut segments = Vec::new();
                    for name in entries {
                        unchanged(parse_segment_name(&name).is_some())?;
                        segments.push(Member {
                            stamp: budget.inspect(&child, &name, Kind::File)?,
                            name,
                            contents: Contents::File,
                        });
                    }
                    Contents::Events(segments)
                } else {
                    unchanged(depth < MAX_CHILD_DEPTH)?;
                    Contents::Children(scan_children(&child, &entries, depth + 1, budget)?)
                };
                (stamp, contents)
            }
            // In particular, a lease may own the family without holding any flock.
            _ => return Err(uncertain()),
        };
        let member = Member {
            name: name.clone(),
            stamp,
            contents,
        };
        if matches!(member.contents, Contents::Journal) {
            journal = Some(member);
        } else {
            members.push(member);
        }
    }
    // Keep the anchor (and its lock) until all of its sidecars are removed.
    members.push(journal.ok_or_else(uncertain)?);
    Ok(Family(members))
}

fn scan_children(
    dir: &fsops::Dir,
    entries: &[String],
    depth: usize,
    budget: &mut Budget,
) -> io::Result<Vec<Family>> {
    use std::collections::BTreeMap;

    let mut groups = BTreeMap::<&str, Vec<String>>::new();
    for name in entries {
        let stem = name.split('.').next().ok_or_else(uncertain)?;
        unchanged(child_id(stem).is_some())?;
        groups.entry(stem).or_default().push(name.clone());
    }
    groups
        .into_iter()
        .map(|(stem, entries)| scan_family(dir, &entries, stem, depth, budget))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn lock_journals(
    dir: &fsops::Dir,
    family: &Family,
    id: &str,
    live_journal: &Path,
    live_parent: Option<&Path>,
    exclusive: bool,
    already_locked: Option<&std::fs::Metadata>,
    locks: &mut Vec<File>,
) -> io::Result<()> {
    let journal = family.0.last().ok_or_else(uncertain)?;
    unchanged(stamp_at(dir, &journal.name)? == journal.stamp)?;
    let file = fsops::open_at_no_follow(dir, &journal.name, libc::O_RDONLY | libc::O_NONBLOCK)?;
    unchanged(stamp_file(&file)? == journal.stamp)?;
    if !already_locked.is_some_and(|meta| journal.stamp.matches_metadata(meta)) {
        native::lock_journal(&file, exclusive)?;
    }
    check_header(&file, id, live_parent)?;
    locks.push(file);
    for m in &family.0 {
        if let Contents::Lease(files) = &m.contents {
            let sub = open_checked_dir(dir, &m.name, m.stamp)?;
            for f in files {
                pin_fenced(&sub, &f.name, f.stamp, id, live_parent, exclusive, locks)?;
            }
        }
    }
    lock_children(dir, family, live_journal, exclusive, already_locked, locks)
}

fn pin_fenced(
    dir: &fsops::Dir,
    name: &str,
    stamp: Stamp,
    id: &str,
    parent: Option<&Path>,
    exclusive: bool,
    locks: &mut Vec<File>,
) -> io::Result<()> {
    if let Some((_, journal)) = crate::lease::fenced_member(name) {
        let file = fsops::open_at_no_follow(dir, name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        unchanged(stamp_file(&file)? == stamp)?;
        native::lock_journal(&file, exclusive)?;
        if journal {
            check_header(&file, id, parent)?
        }
        locks.push(file);
    }
    Ok(())
}

fn check_header(file: &File, id: &str, live_parent: Option<&Path>) -> io::Result<()> {
    let mut line = Vec::new();
    BufReader::new(file)
        .take(MAX_HEADER_BYTES)
        .read_until(b'\n', &mut line)?;
    unchanged(line.last() == Some(&b'\n'))?;
    let header = decode_pi_header(&line).map_err(|_| uncertain())?;
    validate_pi_header(&header).map_err(|_| uncertain())?;
    unchanged(header.id == id)?;
    if let Some(parent) = live_parent {
        // Archive moves the directory, but not the linkage in its child journals.
        let expected = std::path::absolute(parent)?;
        let link = header.parent_session.as_deref().ok_or_else(uncertain)?;
        unchanged(std::path::absolute(link)? == expected)?;
    }
    Ok(())
}

fn lock_children(
    dir: &fsops::Dir,
    family: &Family,
    live_journal: &Path,
    exclusive: bool,
    already_locked: Option<&std::fs::Metadata>,
    locks: &mut Vec<File>,
) -> io::Result<()> {
    for member in &family.0 {
        if let Contents::Children(children) = &member.contents {
            let child_dir = open_checked_dir(dir, &member.name, member.stamp)?;
            let live_dir: PathBuf = live_journal.with_extension("");
            for child in children {
                let name = &child.0.last().ok_or_else(uncertain)?.name;
                let child_id = name
                    .strip_suffix(".jsonl")
                    .and_then(child_id)
                    .ok_or_else(uncertain)?;
                lock_journals(
                    &child_dir,
                    child,
                    child_id,
                    &live_dir.join(name),
                    Some(live_journal),
                    exclusive,
                    already_locked,
                    locks,
                )?;
            }
        }
    }
    Ok(())
}

impl Family {
    fn managed(&self) -> bool {
        self.0.iter().any(|m| match &m.contents {
            Contents::Lease(_) => true,
            Contents::Children(c) => c.iter().any(Family::managed),
            _ => false,
        })
    }
    fn remove(&self, dir: &fsops::Dir) -> io::Result<()> {
        for member in &self.0 {
            member.remove(dir)?;
        }
        fsops::sync_dir(dir)
    }
}

impl Member {
    fn remove(&self, dir: &fsops::Dir) -> io::Result<()> {
        unchanged(stamp_at(dir, &self.name)? == self.stamp)?;
        match &self.contents {
            Contents::File | Contents::Journal => fsops::unlink_at(dir, &self.name),
            Contents::Lease(_) | Contents::Events(_) | Contents::Children(_) => {
                let child = open_checked_dir(dir, &self.name, self.stamp)?;
                match &self.contents {
                    Contents::Lease(segments) | Contents::Events(segments) => {
                        for segment in segments {
                            segment.remove(&child)?;
                        }
                    }
                    Contents::Children(children) => {
                        for family in children {
                            family.remove(&child)?;
                        }
                    }
                    _ => return Err(uncertain()),
                }
                fsops::sync_dir(&child)?;
                unchanged(stamp_at(dir, &self.name)?.same_identity(self.stamp))?;
                remove_empty_directory(dir, &self.name)
            }
        }
    }
}

fn open_checked_dir(dir: &fsops::Dir, name: &str, expected: Stamp) -> io::Result<fsops::Dir> {
    let child = fsops::open_dir_at_no_follow(dir, name)?;
    unchanged(stamp_dir(&child)? == expected)?;
    Ok(child)
}

fn names(dir: &fsops::Dir) -> io::Result<Vec<String>> {
    let mut entries = fsops::read_directory_names(dir, MAX_ENTRIES)?;
    entries.sort_unstable();
    Ok(entries)
}

fn suffix<'a>(name: &'a str, stem: &str) -> Option<&'a str> {
    let (prefix, rest) = name.split_at_checked(stem.len())?;
    (prefix.eq_ignore_ascii_case(stem) && (rest.is_empty() || rest.starts_with('.')))
        .then_some(rest)
}

fn workspace_key(key: &str) -> bool {
    matches!(key.len(), 16 | 32) && key.bytes().all(|b| b.is_ascii_hexdigit())
}

fn child_id(stem: &str) -> Option<&str> {
    let (task, child) = stem.strip_prefix('t')?.split_once('-')?;
    let task_number = task.parse::<u64>().ok()?;
    (task_number != 0 && task.bytes().all(|b| b.is_ascii_digit()) && is_session_id(child))
        .then_some(child)
}

fn unchanged(yes: bool) -> io::Result<()> {
    if yes { Ok(()) } else { Err(uncertain()) }
}

fn uncertain() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "session family is not safe to expire",
    )
}
