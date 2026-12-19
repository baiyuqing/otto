//! Event log tests: offsets, append and read, validation, recovery,
//! retention, writer states, per-turn reads and fault injection. Every test
//! runs offline in its own temporary directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use super::*;

mod append_read;
mod faults;
mod limits;
mod offset;
mod open_paths;
mod recovery;
mod retention;
mod segments;
mod turns;
mod validation;
mod writer_states;

/// A session file path in a temporary directory. The session file itself is
/// never created: the event log must not need it.
pub(super) struct Fixture {
    pub(super) dir: tempfile::TempDir,
    pub(super) session: PathBuf,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let session = dir.path().join(format!("{}.jsonl", "5".repeat(32)));
        Self { dir, session }
    }

    pub(super) fn open(&self) -> EventLog {
        EventLog::open(&self.session, None, None).expect("open event log")
    }

    pub(super) fn events_dir(&self) -> PathBuf {
        self.session.with_extension("events")
    }

    pub(super) fn segment_path(&self, segment: u64, turn_id: &str) -> PathBuf {
        self.events_dir()
            .join(naming::segment_file_name(segment, turn_id))
    }
}

/// A 32-character turn id.
pub(super) fn turn(n: u8) -> String {
    format!("{n:032x}")
}

pub(super) fn delta(text: &str) -> Vec<u8> {
    format!(r#"{{"type":"text_delta","text":"{text}"}}"#).into_bytes()
}

pub(super) fn turn_end(status: &str) -> Vec<u8> {
    format!(r#"{{"type":"turn_end","status":"{status}"}}"#).into_bytes()
}

/// The records as they are laid out in a segment file.
pub(super) fn framed(records: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for record in records {
        bytes.extend_from_slice(record);
        bytes.push(b'\n');
    }
    bytes
}

/// The records in `bytes`, without their newlines.
pub(super) fn split(bytes: &[u8]) -> Vec<Vec<u8>> {
    assert!(bytes.is_empty() || bytes.ends_with(b"\n"), "partial record");
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

/// Writes one finished turn: `records` and a `turn_end` record.
pub(super) fn finished_turn(log: &EventLog, n: u8, records: &[Vec<u8>]) -> Offset {
    let mut writer = log.begin_segment(&turn(n)).expect("begin segment");
    let mut batch = records.to_vec();
    batch.push(turn_end("ok"));
    let end = writer.append(&batch).expect("append");
    assert_eq!(writer.state(), WriterState::Ended);
    end
}

/// Reads from `from` until a read returns no records, with `max_bytes` per
/// read. Returns every chunk.
pub(super) fn read_to_tail(log: &EventLog, from: Offset, max_bytes: usize) -> Vec<ReadChunk> {
    let mut chunks = Vec::new();
    let mut at = from;
    loop {
        let chunk = log.read(at, max_bytes).expect("read");
        if chunk.records == 0 {
            assert!(chunk.up_to_date, "an empty chunk is at the tail");
            return chunks;
        }
        assert_eq!(
            u64::try_from(split(&chunk.bytes).len()).expect("count"),
            chunk.records
        );
        at = chunk.next;
        chunks.push(chunk);
        assert!(chunks.len() < 10_000, "read does not advance");
    }
}

/// Sets the modification time of `path` to `seconds` before now.
pub(super) fn age(path: &Path, seconds: u64) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for mtime");
    file.set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .expect("set mtime");
}

pub(super) fn append_raw(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open for append");
    file.write_all(bytes).expect("append raw bytes");
    file.sync_all().expect("sync raw bytes");
}

/// A writer authority that can be revoked.
#[derive(Debug)]
pub(super) struct Authority(pub(super) AtomicBool);

impl Authority {
    pub(super) fn granted() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self(AtomicBool::new(true)))
    }

    pub(super) fn revoke(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl WriterOwnership for Authority {
    fn check(&self) -> Result<(), String> {
        if self.0.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err("lease lost".into())
        }
    }

    fn release(&self) -> Result<(), String> {
        Ok(())
    }
}
