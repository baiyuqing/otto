//! Recovery of the newest segment when a log is opened.
//!
//! A segment is written only by one process. When that process stopped
//! before it wrote `turn_end`, the file may end in a partial record. The next
//! process that holds the session truncates the file to its last complete
//! record and appends `turn_end` with the status `interrupted`, so every
//! segment but the one being written ends with `turn_end`.

use std::io::SeekFrom;

use otto_core::wire::events::{TURN_END_INTERRUPTED, WireEvent};
use otto_platform::fsops::files::{FileRoot, JournalFile, JournalOpen};

use super::error::EventLogError;
use super::scan::{complete_end, is_turn_end};
use super::state::{SegmentInfo, SegmentPhase};
use super::{MAX_RECORD_BYTES, MAX_SEGMENT_BYTES};
use crate::WriterOwnership;

/// Brings the newest segment to an ended state. A segment whose last
/// complete record is `turn_end` is not changed. The caller holds the
/// session; `ownership` is checked before the first write.
pub(super) fn recover_newest(
    dir: &dyn FileRoot,
    info: &mut SegmentInfo,
    ownership: Option<&dyn WriterOwnership>,
) -> Result<(), EventLogError> {
    let mut file = dir
        .open_journal(&info.name, JournalOpen::ReadWrite)
        .map_err(EventLogError::io("open newest segment"))?;
    // A second process that still writes this segment holds the lock.
    file.lock_exclusive()
        .map_err(EventLogError::io("lock newest segment"))?;
    let len = file
        .metadata()
        .map_err(EventLogError::io("stat newest segment"))?
        .len();
    if len > MAX_SEGMENT_BYTES {
        return Err(EventLogError::Corrupt(
            "a segment is over the size limit".into(),
        ));
    }
    let end = complete_end(file.as_mut(), len).map_err(EventLogError::io("scan newest segment"))?;
    if last_record_is_turn_end(file.as_mut(), end).map_err(EventLogError::io("read last record"))? {
        info.end = end;
        info.phase = SegmentPhase::Ended;
        return Ok(());
    }
    if let Some(ownership) = ownership {
        ownership.check().map_err(EventLogError::Ownership)?;
    }
    if len > end {
        file.set_len(end)
            .map_err(EventLogError::io("truncate newest segment"))?;
        file.sync_all()
            .map_err(EventLogError::io("sync truncated segment"))?;
    }
    let mut record = serde_json::to_vec(&WireEvent::turn_end(TURN_END_INTERRUPTED, ""))
        .map_err(|error| EventLogError::Corrupt(format!("encode turn_end: {error}")))?;
    record.push(b'\n');
    file.seek(SeekFrom::Start(end))
        .map_err(EventLogError::io("seek newest segment"))?;
    file.write_all(&record)
        .map_err(EventLogError::io("write interrupted record"))?;
    file.sync_all()
        .map_err(EventLogError::io("sync interrupted record"))?;
    info.end = end + record.len() as u64;
    info.phase = SegmentPhase::Ended;
    Ok(())
}

/// True when the record that ends at `end`, a record boundary, has the type
/// `turn_end`. A record over [`MAX_RECORD_BYTES`] is not read.
fn last_record_is_turn_end(file: &mut dyn JournalFile, end: u64) -> std::io::Result<bool> {
    if end == 0 {
        return Ok(false);
    }
    // The record is [start, end - 1); byte end - 1 is its `\n`.
    let start = complete_end(file, end - 1)?;
    let body = end - 1 - start;
    if body > MAX_RECORD_BYTES as u64 {
        return Ok(false);
    }
    let mut record = vec![0u8; body as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut record)?;
    Ok(is_turn_end(&record))
}
