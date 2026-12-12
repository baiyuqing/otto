//! The lifecycle query of the agent seam over the neutral memory port: one
//! `lifecycle` call per chunk of at most `MAX_LIFECYCLE_IDS` requested ids, mapped to record statuses.

use otto_core::agent::memory::{MemoryError, RecordLifecycle, RecordStatus};
use otto_core::memory as port;

use super::ServiceBinding;

impl ServiceBinding {
    /// The status of each id as the service reports it. A service that does
    /// not declare the `lifecycle` operation is not called and yields
    /// `Unknown` for every id. Ids are sent in chunks of at most
    /// `MAX_LIFECYCLE_IDS`, one call per chunk. Ids the service does not return are `Unknown`.
    pub(super) async fn record_lifecycles(
        &self,
        ids: &[String],
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<RecordLifecycle>, MemoryError> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(MemoryError::failure(
                port::Error::new(port::ErrorKind::Closed).to_string(),
            ));
        }
        let unknown = || {
            ids.iter()
                .map(|id| RecordLifecycle {
                    id: id.clone(),
                    revision: None,
                    status: RecordStatus::Unknown,
                })
                .collect::<Vec<_>>()
        };
        if ids.is_empty()
            || self
                .client
                .describe()
                .capability(port::Operation::Lifecycle)
                .is_err()
        {
            return Ok(unknown());
        }
        let mut items = Vec::new();
        for chunk in ids.chunks(port::MAX_LIFECYCLE_IDS) {
            let request = port::LifecycleRequest {
                context: self.context.clone(),
                ids: chunk.to_vec(),
            };
            match self.client.lifecycle(&request, cancel).await {
                Ok(result) => items.extend(result.items),
                Err(error) if error.kind == port::ErrorKind::Unsupported => return Ok(unknown()),
                Err(error) => return Err(agent_memory_error(error)),
            }
        }
        Ok(ids
            .iter()
            .map(|id| {
                let Some(item) = items.iter().find(|item| &item.id == id) else {
                    return RecordLifecycle {
                        id: id.clone(),
                        revision: None,
                        status: RecordStatus::Unknown,
                    };
                };
                use port::LifecycleState as State;
                let status = match item.state {
                    State::Active => RecordStatus::Active,
                    State::NeedsReview => RecordStatus::NeedsReview,
                    State::Superseded => RecordStatus::Superseded {
                        replacement_id: item.replacement_id.clone().unwrap_or_default(),
                    },
                    State::Retracted => RecordStatus::Retracted,
                    State::Expired => RecordStatus::Expired,
                    State::Forgotten => RecordStatus::Forgotten,
                    State::Unknown => RecordStatus::Unknown,
                };
                RecordLifecycle {
                    id: id.clone(),
                    revision: item.revision.clone(),
                    status,
                }
            })
            .collect())
    }
}

pub(super) fn agent_memory_error(error: port::Error) -> MemoryError {
    use otto_core::agent::memory::MemoryErrorKind;
    let kind = match error.diagnostic {
        Some(port::ErrorDiagnostic::Timeout) => MemoryErrorKind::Timeout,
        Some(port::ErrorDiagnostic::Cancelled) => MemoryErrorKind::Cancelled,
        None if error.kind == port::ErrorKind::Canceled => MemoryErrorKind::Cancelled,
        None => MemoryErrorKind::Failure,
    };
    MemoryError::new(kind, error.to_string())
}
