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

#[derive(Debug)]
pub(super) struct LogState {
    /// The pinned event log directory; `None` until it exists.
    pub(super) dir: Option<Arc<dyn FileRoot>>,
    pub(super) segments: BTreeMap<u64, SegmentInfo>,
    pub(super) writer: WriterSlot,
    /// The first error of the last retention pass, until it is taken.
    pub(super) retention_error: Option<String>,
}

impl LogState {
    pub(super) fn newest(&self) -> Option<(u64, &SegmentInfo)> {
        self.segments.iter().next_back().map(|(n, info)| (*n, info))
    }

    pub(super) fn oldest(&self) -> Option<u64> {
        self.segments.keys().next().copied()
    }

    /// The lowest segment number above `segment`.
    pub(super) fn successor(&self, segment: u64) -> Option<u64> {
        self.segments
            .range((Bound::Excluded(segment), Bound::Unbounded))
            .next()
            .map(|(n, _)| *n)
    }

    /// A segment is ended when its last record is `turn_end` or a higher
    /// segment exists.
    pub(super) fn is_ended(&self, segment: u64) -> bool {
        match self.segments.get(&segment) {
            Some(info) => info.phase == SegmentPhase::Ended || self.successor(segment).is_some(),
            None => false,
        }
    }
}
