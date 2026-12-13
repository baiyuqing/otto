//! Names in the event log directory.
//!
//! A segment file is `<segment>.<turn id>.jsonl`: the segment number as 16
//! decimal digits, the 32-character lowercase hexadecimal turn id, and the
//! suffix. Names read from the directory are untrusted, so a name that does
//! not match this form exactly is not a segment.

use std::path::{Path, PathBuf};

/// Length of `<16 digits>.<32 hex>.jsonl`.
const SEGMENT_NAME_LEN: usize = 16 + 1 + 32 + 6;

/// The event log directory of a session: `<id>.jsonl` -> `<id>.events`.
pub(crate) fn events_dir_path(session_path: &Path) -> PathBuf {
    session_path.with_extension("events")
}

/// True when `id` is 32 lowercase hexadecimal characters. Checked before a
/// turn id becomes part of a file name, so it cannot name another path.
pub(crate) fn is_turn_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The file name of segment `segment` for `turn_id`. The caller has checked
/// `turn_id` with [`is_turn_id`].
pub(crate) fn segment_file_name(segment: u64, turn_id: &str) -> String {
    format!("{segment:016}.{turn_id}.jsonl")
}

/// The segment number and turn id in `name`, or `None` when `name` is not a
/// segment file name. Segment numbers start at 1, so `0000000000000000` is
/// rejected.
pub(crate) fn parse_segment_name(name: &str) -> Option<(u64, &str)> {
    if name.len() != SEGMENT_NAME_LEN || !name.is_ascii() {
        return None;
    }
    let (number, rest) = name.split_at(16);
    let turn_id = rest.strip_prefix('.')?.strip_suffix(".jsonl")?;
    if !number.bytes().all(|b| b.is_ascii_digit()) || !is_turn_id(turn_id) {
        return None;
    }
    let segment: u64 = number.parse().ok()?;
    (segment != 0).then_some((segment, turn_id))
}
