//! In-memory view of the segments, shared by the writer and the readers.
//!
//! Every field is read and written under the `Mutex` in [`super::Inner`].
//! The durable end of a segment is the only way a reader learns how far it
//! may read, and the writer changes it only after `sync_all` returned.

use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::Arc;

use otto_platform::fsops::files::FileRoot;

/// Every 256th record of a segment has its byte position in the index.
pub(super) const INDEX_STRIDE: u64 = 256;

/// Whether a segment writer may exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WriterSlot {
    Free,
    /// `begin_segment` is creating the file.
    Starting,
    /// The writer of this segment can still append.
    Active(u64),
}

/// What a segment's file ends with, as far as this process knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SegmentPhase {
    /// This process has a writer that can still append.
    Writing,
    /// The last record is `turn_end`.
    Ended,
    /// A writer failed or was dropped before `turn_end`, or the segment was
    /// found on disk.
    Abandoned,
}

/// Byte positions of records 0, 256, 512, ... of one segment, and the number
/// of records up to the durable end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RecordIndex {
    pub(super) positions: Vec<u64>,
    pub(super) records: u64,
}

#[derive(Clone, Debug)]
pub(super) enum SparseIndex {
    /// A segment found on disk; one scan builds the index on first use.
    Unbuilt,
    Built(RecordIndex),
}

#[derive(Debug)]
pub(super) struct SegmentInfo {
    pub(super) turn_id: String,
    pub(super) name: String,
    /// Durable end: the position after the last record a reader may read.
    pub(super) end: u64,
    pub(super) phase: SegmentPhase,
    pub(super) index: SparseIndex,
}

/// Whether the event log directory exists, and the segments it holds.
///
/// The directory moves from `Absent` to `Present` once, when it is opened
/// at `EventLog::open` or created by the first `begin_segment`. It never
/// returns to `Absent`; retention removes segments, not the directory.
#[derive(Debug)]
pub(super) enum Directory {
    /// `<id>.events` does not exist yet. The log holds no segment.
    Absent,
    /// The pinned event log directory and its retained segments, possibly
    /// none.
    Present {
        root: Arc<dyn FileRoot>,
        segments: BTreeMap<u64, SegmentInfo>,
    },
}

#[derive(Debug)]
pub(super) struct LogState {
    pub(super) directory: Directory,
    pub(super) writer: WriterSlot,
    /// The first error of the last retention pass, until it is taken.
    pub(super) retention_error: Option<String>,
}

impl LogState {
    /// The retained segments; `None` while the directory is absent.
    pub(super) fn segments(&self) -> Option<&BTreeMap<u64, SegmentInfo>> {
        match &self.directory {
            Directory::Absent => None,
            Directory::Present { segments, .. } => Some(segments),
        }
    }

    pub(super) fn segments_mut(&mut self) -> Option<&mut BTreeMap<u64, SegmentInfo>> {
        match &mut self.directory {
            Directory::Absent => None,
            Directory::Present { segments, .. } => Some(segments),
        }
    }

    /// Adds a segment whose file was created in `root`. An `Absent` directory
    /// becomes `Present` with this segment; `begin_segment` has already made
    /// it `Present`, so that case only keeps the insert total.
    pub(super) fn insert_segment(
        &mut self,
        root: &Arc<dyn FileRoot>,
        segment: u64,
        info: SegmentInfo,
    ) {
        match &mut self.directory {
            Directory::Present { segments, .. } => {
                segments.insert(segment, info);
            }
            Directory::Absent => {
                self.directory = Directory::Present {
                    root: Arc::clone(root),
                    segments: BTreeMap::from([(segment, info)]),
                };
            }
        }
    }

    pub(super) fn segment(&self, segment: u64) -> Option<&SegmentInfo> {
        self.segments()?.get(&segment)
    }

    pub(super) fn segment_mut(&mut self, segment: u64) -> Option<&mut SegmentInfo> {
        self.segments_mut()?.get_mut(&segment)
    }

    pub(super) fn newest(&self) -> Option<(u64, &SegmentInfo)> {
        self.segments()?
            .iter()
            .next_back()
            .map(|(n, info)| (*n, info))
    }

    pub(super) fn oldest(&self) -> Option<u64> {
        self.segments()?.keys().next().copied()
    }

    /// The lowest segment number above `segment`.
    pub(super) fn successor(&self, segment: u64) -> Option<u64> {
        self.segments()?
            .range((Bound::Excluded(segment), Bound::Unbounded))
            .next()
            .map(|(n, _)| *n)
    }

    /// A segment is ended when its last record is `turn_end` or a higher
    /// segment exists.
    pub(super) fn is_ended(&self, segment: u64) -> bool {
        match self.segment(segment) {
            Some(info) => info.phase == SegmentPhase::Ended || self.successor(segment).is_some(),
            None => false,
        }
    }
}
