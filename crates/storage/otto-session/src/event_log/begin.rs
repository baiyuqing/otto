//! Starting a segment: the retention rule, the number and the new file.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::time::SystemTime;

use otto_platform::fsops::files::{FileRoot, JournalOpen};

use super::EventLog;
use super::error::EventLogError;
use super::naming::{is_turn_id, segment_file_name};
use super::state::{Directory, RecordIndex, SegmentInfo, SegmentPhase, SparseIndex, WriterSlot};
use super::writer::SegmentWriter;

/// The largest segment number whose 16-digit text still sorts as a number.
const MAX_SEGMENT_NUMBER: u64 = 9_999_999_999_999_999;

impl EventLog {
    /// Starts the segment of turn `turn_id`: deletes the segments retention
    /// no longer keeps, creates `<next number>.<turn id>.jsonl` exclusively
    /// with mode 0600, and syncs the directory. The next number is the
    /// highest existing one plus one, and 1 for an empty log. Fails with
    /// [`EventLogError::WriterActive`] while another writer can still
    /// append, and with [`EventLogError::DuplicateTurn`] when a retained
    /// segment already belongs to `turn_id`.
    ///
    /// A segment that retention could not delete does not fail the call: the
    /// file stays, the next call tries again, and the error text is kept for
    /// [`EventLog::take_retention_error`].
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
        let retention_error = self.apply_retention(dir.as_ref());
        {
            let mut state = self.inner.lock();
            state.retention_error = retention_error.map(|error| error.to_string());
            if state
                .segments()
                .is_some_and(|segments| segments.values().any(|info| info.turn_id == turn_id))
            {
                return Err(EventLogError::DuplicateTurn);
            }
        }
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
        state.insert_segment(
            &dir,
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
        if let Directory::Present { root, .. } = &self.inner.lock().directory {
            return Ok(Arc::clone(root));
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
        let mut state = self.inner.lock();
        match &state.directory {
            // Another caller published the directory first; keep its table.
            Directory::Present { root, .. } => Ok(Arc::clone(root)),
            Directory::Absent => {
                state.directory = Directory::Present {
                    root: Arc::clone(&dir),
                    segments: BTreeMap::new(),
                };
                Ok(dir)
            }
        }
    }

    /// Removes `segment` from the table after retention deleted its file or
    /// found it gone.
    fn forget_segment(&self, segment: u64) {
        if let Some(segments) = self.inner.lock().segments_mut() {
            segments.remove(&segment);
        }
    }

    /// The error text of the retention pass of the last
    /// [`EventLog::begin_segment`], once. `None` when every expired segment
    /// was deleted.
    pub fn take_retention_error(&self) -> Option<String> {
        self.inner.lock().retention_error.take()
    }

    /// Deletes every segment but the newest whose file modification time is
    /// older than the retention. A segment that is already gone is dropped
    /// from the table. A segment that cannot be examined or deleted is kept
    /// and the pass continues with the next one; the first such error is
    /// returned.
    fn apply_retention(&self, dir: &dyn FileRoot) -> Option<EventLogError> {
        let retention = self.inner.retention.filter(|limit| !limit.is_zero())?;
        let mut first_error: Option<EventLogError> = None;
        let candidates: Vec<(u64, String)> = {
            let state = self.inner.lock();
            let newest = state.newest().map(|(segment, _)| segment);
            state
                .segments()
                .into_iter()
                .flatten()
                .filter(|(segment, _)| Some(**segment) != newest)
                .map(|(segment, info)| (*segment, info.name.clone()))
                .collect()
        };
        let now = SystemTime::now();
        let mut removed = false;
        for (segment, name) in candidates {
            let modified = match dir.open_journal(&name, JournalOpen::ReadOnly) {
                Ok(file) => match file.metadata().and_then(|metadata| metadata.modified()) {
                    Ok(modified) => modified,
                    Err(error) => {
                        first_error.get_or_insert(EventLogError::io("stat segment")(error));
                        continue;
                    }
                },
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.forget_segment(segment);
                    continue;
                }
                Err(error) => {
                    first_error.get_or_insert(EventLogError::io("open segment")(error));
                    continue;
                }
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
                Err(error) => {
                    first_error.get_or_insert(EventLogError::io("remove segment")(error));
                    continue;
                }
            }
            self.forget_segment(segment);
        }
        if removed && let Err(error) = dir.sync_all() {
            first_error.get_or_insert(EventLogError::io("sync directory")(error));
        }
        first_error
    }
}
