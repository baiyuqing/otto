//! Takeover of the newest event log segment.
//!
//! The holder of an unreleased epoch may still hold the newest segment of
//! `<id>.events/` open, so its tail may be a partial record and a late write
//! may arrive. The segment gets the treatment [`move_aside_log`] gives the
//! session log: it is renamed into the lease directory as
//! `fenced-<epoch>.<segment file name>`, and a copy cut after its last
//! complete record is written back under the original name through a temp
//! file. A late write from the stopped holder goes to the renamed file.
//! `EventLog::open` appends the `interrupted` `turn_end` record afterwards.

use super::*;

use std::io::{Read, Seek, SeekFrom, Write};

use crate::event_log::complete_end;
use crate::event_log::naming::{events_dir_path, parse_segment_name};

/// Most directory entries read from the event log directory or the lease
/// directory.
const MAX_ENTRIES: usize = 65_536;

/// A segment of the event log moved into the lease directory.
struct Fenced {
    segment: u64,
    epoch: u64,
    /// The original segment file name.
    name: String,
}

/// Moves the newest event log segment of `session_path` aside when taking
/// over epoch `epoch`, and restores a copy holding only complete records.
///
/// A missing or empty event log directory is not an error. When an earlier
/// attempt stopped after the rename, the fenced segment has a higher number
/// than anything left in the event log directory; the restore then completes
/// from that fenced file, whatever epoch it was fenced at. A source over
/// [`otto_core::session::MAX_SESSION_FILE_BYTES`] is an error. Both
/// directories are synced before the call returns.
pub(super) fn move_aside_event_segment(
    session_path: &Path,
    dir_path: &Path,
    epoch: u64,
) -> std::io::Result<()> {
    let events_dir = events_dir_path(session_path);
    let newest = newest_segment(&events_dir)?;
    let pending = highest_fenced(dir_path)?;
    if let Some(fenced) =
        pending.filter(|fenced| fenced.segment > newest.as_ref().map_or(0, |(segment, _)| *segment))
    {
        let source = dir_path.join(format!("fenced-{}.{}", fenced.epoch, fenced.name));
        return restore(&source, &events_dir, &fenced.name, dir_path);
    }
    let Some((_, name)) = newest else {
        return Ok(());
    };
    let live = events_dir.join(&name);
    let metadata = std::fs::symlink_metadata(&live)?;
    if !metadata.is_file() {
        return Err(invalid("an event log segment is not a regular file"));
    }
    check_size(metadata.len())?;
    let fenced_path = dir_path.join(format!("fenced-{epoch}.{name}"));
    std::fs::rename(&live, &fenced_path)?;
    restore(&fenced_path, &events_dir, &name, dir_path)
}

/// Writes the complete records of `source` to `<events_dir>/<name>`.
fn restore(source: &Path, events_dir: &Path, name: &str, dir_path: &Path) -> std::io::Result<()> {
    let mut file = fsops::open_no_follow(source, libc::O_RDONLY)?;
    let len = file.metadata()?.len();
    check_size(len)?;
    let complete = complete_end(&mut file, len)?;
    match std::fs::create_dir(events_dir) {
        Ok(()) => {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(events_dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let suffix = otto_platform::random::random_hex::<8>()?;
    let temp_path = events_dir.join(format!("restore.tmp-{suffix}"));
    let written = (|| -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        // 0600, as for the segment the writer creates.
        let mut temp = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC)
            .open(&temp_path)?;
        file.seek(SeekFrom::Start(0))?;
        std::io::copy(&mut (&mut file).take(complete), &mut temp)?;
        temp.flush()?;
        temp.sync_all()?;
        std::fs::rename(&temp_path, events_dir.join(name))
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    std::fs::File::open(events_dir)?.sync_all()?;
    std::fs::File::open(dir_path)?.sync_all()?;
    Ok(())
}

fn check_size(len: u64) -> std::io::Result<()> {
    let max = otto_core::session::MAX_SESSION_FILE_BYTES as u64;
    if len > max {
        return Err(invalid(&format!(
            "an event log segment is {len} bytes, over the {max}-byte limit"
        )));
    }
    Ok(())
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.to_owned())
}

/// The highest segment in `events_dir` and its file name. `None` when the
/// directory does not exist or holds no segment.
fn newest_segment(events_dir: &Path) -> std::io::Result<Option<(u64, String)>> {
    match std::fs::symlink_metadata(events_dir) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => return Err(invalid("the event log path is not a directory")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut newest: Option<(u64, String)> = None;
    for (count, entry) in std::fs::read_dir(events_dir)?.enumerate() {
        if count >= MAX_ENTRIES {
            return Err(invalid("the event log directory has too many entries"));
        }
        let name = entry?.file_name();
        let Some((segment, _)) = name.to_str().and_then(parse_segment_name) else {
            continue;
        };
        if newest
            .as_ref()
            .is_none_or(|(highest, _)| segment > *highest)
        {
            newest = name.to_str().map(|name| (segment, name.to_owned()));
        }
    }
    Ok(newest)
}

/// The fenced event log segment with the highest segment number, and among
/// those the highest epoch.
fn highest_fenced(dir_path: &Path) -> std::io::Result<Option<Fenced>> {
    let mut highest: Option<Fenced> = None;
    for (count, entry) in std::fs::read_dir(dir_path)?.enumerate() {
        if count >= MAX_ENTRIES {
            return Err(invalid("the lease directory has too many entries"));
        }
        let name = entry?.file_name();
        let Some(rest) = name.to_str().and_then(|name| name.strip_prefix("fenced-")) else {
            continue;
        };
        let Some((epoch, segment_name)) = rest.split_once('.') else {
            continue;
        };
        let (Ok(epoch), Some((segment, _))) =
            (epoch.parse::<u64>(), parse_segment_name(segment_name))
        else {
            continue;
        };
        let better = highest
            .as_ref()
            .is_none_or(|best| (segment, epoch) > (best.segment, best.epoch));
        if better {
            highest = Some(Fenced {
                segment,
                epoch,
                name: segment_name.to_owned(),
            });
        }
    }
    Ok(highest)
}
