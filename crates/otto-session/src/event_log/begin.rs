//! Starting a segment: the retention rule, the number and the new file.

use std::io;
use std::sync::Arc;
use std::time::SystemTime;

use otto_platform::fsops::files::{FileRoot, JournalOpen};

use super::EventLog;
use super::error::EventLogError;
use super::naming::{is_turn_id, segment_file_name};
use super::state::{RecordIndex, SegmentInfo, SegmentPhase, SparseIndex, WriterSlot};
use super::writer::SegmentWriter;

/// The largest segment number whose 16-digit text still sorts as a number.
const MAX_SEGMENT_NUMBER: u64 = 9_999_999_999_999_999;

impl EventLog {
    /// Starts the segment of turn `turn_id`: deletes the segments retention
    /// no longer keeps, creates `<next number>.<turn id>.jsonl` exclusively
    /// with mode 0600, and syncs the directory. The next number is the
    /// highest existing one plus one, and 1 for an empty log. Fails with
    /// [`EventLogError::WriterActive`] while another writer can still
    /// append.
    pub fn begin_segment(&self, turn_id: &str) -> Result<SegmentWriter, EventLogError> {
        if !is_turn_id(turn_id) {
            return Err(EventLogError::InvalidTurnId);
        }
        {
            let mut state = self.inner.lock();
            if state.writer != WriterSlot::Free {
                return Err(EventLogError::WriterActive);
            }
            state.writer = WriterSlot::Starting;
        }
        match self.start_segment(turn_id) {
            Ok(writer) => Ok(writer),
            Err(error) => {
                self.inner.lock().writer = WriterSlot::Free;
                Err(error)
            }
        }
    }

    fn start_segment(&self, turn_id: &str) -> Result<SegmentWriter, EventLogError> {
        let dir = self.ensure_directory()?;
        self.apply_retention(dir.as_ref())?;
        let segment = match self.inner.lock().newest() {
            Some((newest, _)) if newest >= MAX_SEGMENT_NUMBER => {
                return Err(EventLogError::Corrupt(
                    "segment numbers are exhausted".into(),
                ));
            }
            Some((newest, _)) => newest + 1,
            None => 1,
        };
        let name = segment_file_name(segment, turn_id);
        let file = dir
            .open_journal(&name, JournalOpen::CreateNew)
            .map_err(EventLogError::io("create segment"))?;
        let published = file
            .lock_exclusive()
            .map_err(EventLogError::io("lock segment"))
            .and_then(|()| dir.sync_all().map_err(EventLogError::io("sync directory")));
        if let Err(error) = published {
            drop(file);
            let _ = dir.remove_journal(&name);
            return Err(error);
        }
        let mut state = self.inner.lock();
        state.segments.insert(
            segment,
            SegmentInfo {
                turn_id: turn_id.to_owned(),
                name,
                end: 0,
                phase: SegmentPhase::Writing,
                index: SparseIndex::Built(RecordIndex::default()),
            },
        );
        state.writer = WriterSlot::Active(segment);
        drop(state);
        Ok(SegmentWriter::new(Arc::clone(&self.inner), segment, file))
    }

    /// The pinned event log directory, created on first use.
    fn ensure_directory(&self) -> Result<Arc<dyn FileRoot>, EventLogError> {
        if let Some(dir) = self.inner.lock().dir.clone() {
            return Ok(dir);
        }
        let parent = self
            .inner
            .driver
            .open_root(&self.inner.parent)
            .map_err(EventLogError::io("open session directory"))?;
        match parent.create_directory(&self.inner.dir_name) {
            Ok(()) => parent
                .sync_all()
                .map_err(EventLogError::io("sync session directory"))?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(EventLogError::io("create directory")(error)),
        }
        let dir: Arc<dyn FileRoot> = Arc::from(
            parent
                .open_directory(&self.inner.dir_name)
                .map_err(EventLogError::io("open directory"))?,
        );
        self.inner.lock().dir = Some(Arc::clone(&dir));
        Ok(dir)
    }

    /// Deletes every segment but the newest whose file modification time is
    /// older than the retention. A segment that is already gone is dropped
    /// from the table.
    fn apply_retention(&self, dir: &dyn FileRoot) -> Result<(), EventLogError> {
        let Some(retention) = self.inner.retention.filter(|limit| !limit.is_zero()) else {
            return Ok(());
        };
        let candidates: Vec<(u64, String)> = {
            let state = self.inner.lock();
            let newest = state.newest().map(|(segment, _)| segment);
            state
                .segments
                .iter()
                .filter(|(segment, _)| Some(**segment) != newest)
                .map(|(segment, info)| (*segment, info.name.clone()))
                .collect()
        };
        let now = SystemTime::now();
        let mut removed = false;
        for (segment, name) in candidates {
            let modified = match dir.open_journal(&name, JournalOpen::ReadOnly) {
                Ok(file) => file
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .map_err(EventLogError::io("stat segment"))?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.inner.lock().segments.remove(&segment);
                    continue;
                }
                Err(error) => return Err(EventLogError::io("open segment")(error)),
            };
            if !now
                .duration_since(modified)
                .is_ok_and(|age| age > retention)
            {
                continue;
            }
            match dir.remove_journal(&name) {
                Ok(()) => removed = true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(EventLogError::io("remove segment")(error)),
            }
            self.inner.lock().segments.remove(&segment);
        }
        if removed {
            dir.sync_all()
                .map_err(EventLogError::io("sync directory"))?;
        }
        Ok(())
    }
}
