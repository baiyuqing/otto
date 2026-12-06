//! Write-ahead manifest. Recovery walks surviving names, never paths supplied
//! by the manifest. Directory timestamps can change as children disappear;
//! unchanged file stamps and journal identities are still required.
use super::*;
use std::collections::BTreeMap;
use std::io::Write;

pub(super) const EXT: &str = ".expiry-v1";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
pub(super) fn name(id: &str) -> String {
    format!("{id}{EXT}")
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Manifest {
    id: String,
    parent: Stamp,
    files: BTreeMap<PathBuf, Stamp>,
}
fn record(out: &mut BTreeMap<PathBuf, Stamp>, base: &Path, members: &[Member]) {
    for m in members {
        let path = base.join(&m.name);
        out.insert(path.clone(), m.stamp);
        match &m.contents {
            Contents::Events(files) | Contents::Lease(files) => record(out, &path, files),
            Contents::Children(groups) => {
                for family in groups {
                    record(out, &path, &family.0)
                }
            }
            _ => (),
        }
    }
}
pub(super) fn publish(dir: &fsops::Dir, id: &str, family: &Family) -> io::Result<()> {
    let mut manifest = Manifest {
        id: id.to_owned(),
        parent: stamp_dir(dir)?,
        files: BTreeMap::new(),
    };
    record(&mut manifest.files, Path::new(""), &family.0);
    let bytes = serde_json::to_vec(&manifest)?;
    unchanged(bytes.len() as u64 <= MAX_BYTES)?;
    // A crash before publication leaves only an inert scratch file. Never
    // unlink a pre-existing name merely because it resembles such a file.
    let stage = format!(
        ".expiry-stage-{id}-{}",
        otto_platform::random::random_hex::<8>()?
    );
    let mut file = fsops::create_at_no_follow(dir, &stage, libc::O_EXCL | libc::O_WRONLY, 0o600)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fsops::publish_directory(dir, &stage, &name(id), false)?;
    fsops::sync_dir(dir)
}
pub(super) fn finish(dir: &fsops::Dir, id: &str) -> io::Result<()> {
    fsops::sync_dir(dir)?;
    fsops::unlink_at(dir, &name(id))?;
    fsops::sync_dir(dir)
}

pub(super) fn recover(dir: &fsops::Dir, id: &str, live: &Path) -> io::Result<()> {
    let claim = name(id);
    let expected = stamp_at(dir, &claim)?;
    unchanged(expected.kind == Kind::File && expected.links == 1)?;
    let file = fsops::open_at_no_follow(dir, &claim, libc::O_RDONLY | libc::O_NONBLOCK)?;
    unchanged(stamp_file(&file)? == expected && file.metadata()?.len() <= MAX_BYTES)?;
    let manifest: Manifest = serde_json::from_reader(file.take(MAX_BYTES + 1))?;
    unchanged(
        manifest.id == id
            && manifest.parent.same_identity(stamp_dir(dir)?)
            && manifest.files.len() <= MAX_FAMILY_ENTRIES,
    )?;
    fsops::sync_dir(dir)?; // Claim may have survived a failed publication sync.
    let mut locks = Vec::new();
    let entries = names(dir)?
        .into_iter()
        .filter(|n| n != &claim && suffix(n, id).is_some())
        .collect::<Vec<_>>();
    let mut family = remaining(
        dir,
        Path::new(""),
        &entries,
        &manifest,
        &mut locks,
        live,
        None,
        id,
        0,
    )?;
    // At every level keep journal anchors until their sidecars are gone.
    family.sort_by_key(|m| matches!(m.contents, Contents::Journal));
    Family(family).remove(dir)?;
    unchanged(stamp_at(dir, &claim)? == expected)?;
    finish(dir, id)
}
#[allow(clippy::too_many_arguments)]
fn remaining(
    dir: &fsops::Dir,
    base: &Path,
    entries: &[String],
    manifest: &Manifest,
    locks: &mut Vec<File>,
    live: &Path,
    parent: Option<&Path>,
    stem: &str,
    depth: usize,
) -> io::Result<Vec<Member>> {
    unchanged(depth <= MAX_CHILD_DEPTH)?;
    let mut members = Vec::new();
    for n in entries {
        let ext = n.strip_prefix(stem).ok_or_else(uncertain)?;
        let path = base.join(n);
        let saved = *manifest.files.get(&path).ok_or_else(uncertain)?;
        let stamp = stamp_at(dir, n)?;
        let contents = match ext {
            ".jsonl" => {
                unchanged(stamp == saved && stamp.kind == Kind::File && stamp.links == 1)?;
                let file = fsops::open_at_no_follow(dir, n, libc::O_RDONLY | libc::O_NONBLOCK)?;
                unchanged(stamp_file(&file)? == stamp)?;
                native::lock_journal(&file, true)?;
                check_header(&file, child_id(stem).unwrap_or(stem), parent)?;
                locks.push(file);
                Contents::Journal
            }
            ext if SIDECARS.contains(&ext) => {
                unchanged(stamp == saved && stamp.kind == Kind::File && stamp.links == 1)?;
                Contents::File
            }
            "" | ".events" | ".lease" => {
                unchanged(stamp.kind == Kind::Directory && stamp.same_identity(saved))?;
                let sub = open_checked_dir(dir, n, stamp)?;
                let names = names(&sub)?;
                if ext.is_empty() {
                    let mut groups = BTreeMap::<String, Vec<String>>::new();
                    for n in names {
                        let (s, _) = n.split_once('.').unwrap_or((&n, ""));
                        unchanged(child_id(s).is_some())?;
                        groups.entry(s.to_owned()).or_default().push(n);
                    }
                    let mut children = Vec::new();
                    for (s, entries) in groups {
                        let child = live.with_extension("").join(format!("{s}.jsonl"));
                        children.push(Family(remaining(
                            &sub,
                            &path,
                            &entries,
                            manifest,
                            locks,
                            &child,
                            Some(live),
                            &s,
                            depth + 1,
                        )?));
                    }
                    Contents::Children(children)
                } else {
                    let mut files = Vec::new();
                    for n in names {
                        unchanged(if ext == ".events" {
                            parse_segment_name(&n).is_some()
                        } else {
                            crate::lease::retention_member(&n)
                        })?;
                        let st = stamp_at(&sub, &n)?;
                        unchanged(
                            manifest.files.get(&path.join(&n)) == Some(&st)
                                && st.kind == Kind::File
                                && st.links == 1,
                        )?;
                        if ext == ".lease" {
                            pin_fenced(
                                &sub,
                                &n,
                                st,
                                child_id(stem).unwrap_or(stem),
                                parent,
                                true,
                                locks,
                            )?;
                        }
                        files.push(Member {
                            name: n,
                            stamp: st,
                            contents: Contents::File,
                        });
                    }
                    Contents::Events(files)
                }
            }
            _ => return Err(uncertain()),
        };
        members.push(Member {
            name: n.clone(),
            stamp,
            contents,
        });
    }
    members.sort_by_key(|m| matches!(m.contents, Contents::Journal));
    Ok(members)
}
