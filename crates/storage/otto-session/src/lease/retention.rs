//! Recognition and liveness checks for lease entries inspected by retention.
use super::*;
use std::collections::BTreeSet;
use std::io::{self, Error, ErrorKind, Read};

fn number(s: &str) -> Option<u64> {
    s.parse::<u64>()
        .ok()
        .filter(|n| *n != 0 && n.to_string() == s)
}
pub(crate) fn fenced_member(name: &str) -> Option<(u64, bool)> {
    let (epoch, tail) = name.strip_prefix("fenced-")?.split_once('.')?;
    let epoch = number(epoch)?;
    if tail == "jsonl" {
        Some((epoch, true))
    } else {
        crate::event_log::naming::parse_segment_name(tail).map(|_| (epoch, false))
    }
}
pub(crate) fn retention_member(name: &str) -> bool {
    matches!(name, "heartbeat" | "lease.json")
        || name.strip_prefix("epoch-").and_then(number).is_some()
        || fenced_member(name).is_some()
}

/// Never infer release from the clock. Only a release matching the highest
/// published epoch authorizes deletion, and each fenced file must correspond
/// to a previous epoch marker.
pub(crate) fn retention_released<'a>(
    dir: &fsops::Dir,
    names: impl Iterator<Item = &'a str>,
) -> io::Result<()> {
    let invalid = || Error::new(ErrorKind::InvalidData, "lease is not cleanly released");
    let read = |name: &str| -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        fsops::open_at_no_follow(dir, name, libc::O_RDONLY | libc::O_NONBLOCK)?
            .take(4097)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Err(invalid());
        }
        Ok(bytes)
    };
    let mut epochs = BTreeSet::new();
    let mut fenced = Vec::new();
    for name in names {
        if let Some(n) = name.strip_prefix("epoch-").and_then(number) {
            let _: EpochMarker = serde_json::from_slice(&read(name)?).map_err(|_| invalid())?;
            epochs.insert(n);
        } else if let Some((n, _)) = fenced_member(name) {
            fenced.push(n)
        } else if !matches!(name, "heartbeat" | "lease.json") {
            return Err(invalid());
        }
    }
    let highest = *epochs.last().ok_or_else(invalid)?;
    let meta: LeaseMeta = serde_json::from_slice(&read("lease.json")?).map_err(|_| invalid())?;
    let bytes = read("heartbeat")?;
    let heartbeat = parse_heartbeat(&bytes)?;
    if meta.lease_seconds == 0
        || bytes.len() != HEARTBEAT_SIZE
        || !heartbeat.released
        || heartbeat.epoch != highest
        || fenced
            .into_iter()
            .any(|n| n >= highest || !epochs.contains(&n))
    {
        return Err(invalid());
    }
    Ok(())
}
