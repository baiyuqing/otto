//! A fake `MemoryRecall` binding over an in-process table of records, for
//! tests of retraction notices and summary invalidation. A record has a
//! revision that starts at 1 and grows by 1 on each state change.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use otto_core::agent::memory::{
    MemoryError, MemoryRecall, RecallRequest, RecallResult, Record, RecordLifecycle, RecordStatus,
    Scope,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
enum State {
    Active,
    Superseded(String),
    Retracted,
    Forgotten,
}

struct Entry {
    record: Record,
    revision: u32,
    state: State,
}

#[derive(Default)]
pub struct FakeMemory {
    entries: Mutex<Vec<Entry>>,
}

impl FakeMemory {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Adds an active record with the text `<marker> noticefact <key>` and
    /// returns its id.
    pub fn remember(&self, key: &str, marker: &str) -> String {
        let id = format!("rec-{key}");
        self.entries.lock().unwrap().push(Entry {
            record: Record {
                id: id.clone(),
                revision: Some("1".into()),
                scope: Scope {
                    namespace: "user".into(),
                    id: "fixture-user".into(),
                },
                kind: "note".into(),
                key: key.into(),
                text: format!("{marker} noticefact {key}"),
            },
            revision: 1,
            state: State::Active,
        });
        id
    }

    fn change(&self, id: &str, state: State) {
        let mut entries = self.entries.lock().unwrap();
        let entry = entries
            .iter_mut()
            .find(|entry| entry.record.id == id)
            .expect("a known record");
        entry.revision += 1;
        entry.state = state;
    }

    pub fn supersede(&self, id: &str, replacement: &str) {
        self.change(id, State::Superseded(replacement.into()));
    }

    pub fn retract(&self, id: &str) {
        self.change(id, State::Retracted);
    }

    pub fn forget(&self, id: &str) {
        self.change(id, State::Forgotten);
    }
}

#[async_trait::async_trait]
impl MemoryRecall for FakeMemory {
    async fn recall(
        &self,
        _: &RecallRequest,
        _: &CancellationToken,
    ) -> Result<RecallResult, MemoryError> {
        let records: Vec<Record> = self
            .entries
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| matches!(entry.state, State::Active))
            .map(|entry| Record {
                revision: Some(entry.revision.to_string()),
                ..entry.record.clone()
            })
            .collect();
        Ok(RecallResult {
            records,
            used_tokens: 0,
        })
    }

    async fn lifecycle(
        &self,
        ids: &[String],
        _: &CancellationToken,
    ) -> Result<Vec<RecordLifecycle>, MemoryError> {
        let entries = self.entries.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| {
                let Some(entry) = entries.iter().find(|entry| &entry.record.id == id) else {
                    return RecordLifecycle {
                        id: id.clone(),
                        revision: None,
                        status: RecordStatus::Unknown,
                    };
                };
                let (revision, status) = match &entry.state {
                    State::Active => (Some(entry.revision.to_string()), RecordStatus::Active),
                    State::Superseded(replacement_id) => (
                        Some(entry.revision.to_string()),
                        RecordStatus::Superseded {
                            replacement_id: replacement_id.clone(),
                        },
                    ),
                    State::Retracted => (Some(entry.revision.to_string()), RecordStatus::Retracted),
                    State::Forgotten => (None, RecordStatus::Forgotten),
                };
                RecordLifecycle {
                    id: id.clone(),
                    revision,
                    status,
                }
            })
            .collect())
    }
}
