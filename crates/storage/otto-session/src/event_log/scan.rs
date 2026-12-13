//! Reading the directory and the ends of segment files.

use std::collections::BTreeMap;
use std::io::{self, SeekFrom};

use otto_core::wire::events::TURN_END;
use otto_platform::fsops::files::{FileRoot, JournalFile, JournalOpen};

use super::error::EventLogError;
use super::naming::parse_segment_name;
use super::state::{INDEX_STRIDE, RecordIndex, SegmentInfo, SegmentPhase, SparseIndex};
use super::{MAX_RECORD_BYTES, MAX_SEGMENT_BYTES};

/// Most names read from the event log directory. A larger directory fails the
/// scan instead of being read without bound.
pub(super) const MAX_DIRECTORY_ENTRIES: usize = 65_536;

/// Size of the blocks read from a segment.
const BLOCK_BYTES: usize = 64 * 1024;

/// Reads the retained segments. Names that are not segment names are
/// ignored. Each segment's durable end is the position after its last `\n`.
pub(super) fn scan_segments(
    dir: &dyn FileRoot,
) -> Result<BTreeMap<u64, SegmentInfo>, EventLogError> {
    let names = dir
        .list_names(MAX_DIRECTORY_ENTRIES)
        .map_err(EventLogError::io("list directory"))?;
    let mut segments = BTreeMap::new();
    for name in names {
        let Some((segment, turn_id)) = parse_segment_name(&name) else {
            continue;
        };
        let mut file = match dir.open_journal(&name, JournalOpen::ReadOnly) {
            Ok(file) => file,
            // Deleted between the listing and the open.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(EventLogError::io("open segment")(error)),
        };
        let len = file
            .metadata()
            .map_err(EventLogError::io("stat segment"))?
            .len();
        if len > MAX_SEGMENT_BYTES {
            return Err(EventLogError::Corrupt(
                "a segment is over the size limit".into(),
            ));
        }
        let end = complete_end(file.as_mut(), len).map_err(EventLogError::io("scan segment"))?;
        let info = SegmentInfo {
            turn_id: turn_id.to_owned(),
            name: name.clone(),
            end,
            phase: SegmentPhase::Abandoned,
            index: SparseIndex::Unbuilt,
        };
        if segments.insert(segment, info).is_some() {
            return Err(EventLogError::Corrupt(
                "two segment files have the same number".into(),
            ));
        }
    }
    Ok(segments)
}

/// The position after the last `\n` in the first `len` bytes of `file`, or 0
/// when there is none.
pub(crate) fn complete_end(file: &mut dyn JournalFile, len: u64) -> io::Result<u64> {
    if len == 0 {
        return Ok(0);
    }
    let mut last = [0u8; 1];
    file.seek(SeekFrom::Start(len - 1))?;
    file.read_exact(&mut last)?;
    if last[0] == b'\n' {
        return Ok(len);
    }
    let mut block = vec![0u8; BLOCK_BYTES.min(len as usize)];
    let mut position = len;
    while position > 0 {
        let count = (block.len() as u64).min(position) as usize;
        let start = position - count as u64;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut block[..count])?;
        if let Some(index) = block[..count].iter().rposition(|byte| *byte == b'\n') {
            return Ok(start + index as u64 + 1);
        }
        position = start;
    }
    Ok(0)
}

/// What [`collect`] read.
pub(super) struct Collected {
    pub(super) bytes: Vec<u8>,
    pub(super) records: u64,
}

/// Reads whole records from `start` to at most `end`, which must be record
/// boundaries. The first `skip` records are not returned. Reading stops
/// before the record that would take the result past `max_bytes`, but the
/// first returned record is always included.
pub(super) fn collect(
    file: &mut dyn JournalFile,
    start: u64,
    end: u64,
    skip: u64,
    max_bytes: usize,
) -> io::Result<Collected> {
    file.seek(SeekFrom::Start(start))?;
    let mut block = vec![0u8; BLOCK_BYTES.min((end - start) as usize)];
    let mut position = start;
    let mut skipped = 0u64;
    let mut bytes: Vec<u8> = Vec::new();
    // Where the record being read starts in `bytes`.
    let mut record_start = 0usize;
    let mut records = 0u64;
    'blocks: while position < end {
        let count = block.len().min((end - position) as usize);
        file.read_exact(&mut block[..count])?;
        position += count as u64;
        let mut cursor = 0;
        while cursor < count {
            let newline = block[cursor..count].iter().position(|byte| *byte == b'\n');
            let piece_end = newline.map_or(count, |index| cursor + index + 1);
            if skipped >= skip {
                bytes.extend_from_slice(&block[cursor..piece_end]);
                if bytes.len() - record_start > MAX_RECORD_BYTES + 1 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a record is over the size limit",
                    ));
                }
            }
            cursor = piece_end;
            if newline.is_none() {
                continue;
            }
            if skipped < skip {
                skipped += 1;
                continue;
            }
            if bytes.len() > max_bytes && record_start > 0 {
                bytes.truncate(record_start);
                break 'blocks;
            }
            records += 1;
            record_start = bytes.len();
            if bytes.len() >= max_bytes {
                break 'blocks;
            }
        }
    }
    // A trailing partial record is not part of the result.
    bytes.truncate(record_start);
    Ok(Collected { bytes, records })
}

/// Builds the sparse index of the first `end` bytes of a segment, which end
/// on a record boundary, with one scan.
pub(super) fn build_index(file: &mut dyn JournalFile, end: u64) -> io::Result<RecordIndex> {
    let mut index = RecordIndex::default();
    if end == 0 {
        return Ok(index);
    }
    index.positions.push(0);
    file.seek(SeekFrom::Start(0))?;
    let mut block = vec![0u8; BLOCK_BYTES.min(end as usize)];
    let mut position = 0u64;
    while position < end {
        let count = block.len().min((end - position) as usize);
        file.read_exact(&mut block[..count])?;
        for (offset, byte) in block[..count].iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            index.records += 1;
            let next_start = position + offset as u64 + 1;
            if index.records.is_multiple_of(INDEX_STRIDE) && next_start < end {
                index.positions.push(next_start);
            }
        }
        position += count as u64;
    }
    Ok(index)
}

#[derive(serde::Deserialize)]
struct TypeProbe {
    #[serde(rename = "type")]
    event_type: String,
}

/// True when `record`, one JSON document, has the type `turn_end`.
pub(super) fn is_turn_end(record: &[u8]) -> bool {
    let needle = TURN_END.as_bytes();
    record.windows(needle.len()).any(|window| window == needle)
        && serde_json::from_slice::<TypeProbe>(record)
            .is_ok_and(|probe| probe.event_type == TURN_END)
}
