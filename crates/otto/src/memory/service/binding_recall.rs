//! Native store binding for automatic agent recall.

use super::*;

/// The agent seam. The agent knows only the neutral record shape in
/// `otto_core`, so the conversion lives here rather than in the agent.
#[async_trait::async_trait]
impl core_memory::MemoryRecall for Binding {
    fn allows_local_recall_text(&self) -> bool {
        true
    }

    async fn recall(
        &self,
        request: &core_memory::RecallRequest,
        cancel: &CancellationToken,
    ) -> std::result::Result<core_memory::RecallResult, core_memory::MemoryError> {
        if cancel.is_cancelled() {
            return Err(core_memory::MemoryError::new(
                core_memory::MemoryErrorKind::Cancelled,
                ErrorKind::Canceled.message().into(),
            ));
        }
        let result = self
            .recall_inner(
                &RecallRequest {
                    query: request.query.clone(),
                    kinds: Vec::new(),
                    limit: request.limit.max(0) as usize,
                    token_budget: request.token_budget.max(0) as usize,
                },
                true,
            )
            .map_err(|error| core_memory::MemoryError::failure(error.to_string()))?;
        Ok(core_memory::RecallResult {
            records: result
                .records
                .into_iter()
                .map(|record| {
                    let standing = result.standing.contains(&record.id);
                    let in_project_file = result.in_project_file.contains(&record.id);
                    core_memory::Record {
                        in_project_file,
                        ..core_record(record, standing)
                    }
                })
                .collect(),
            used_tokens: result.used_tokens as i64,
            project: result.project.map(|project| core_memory::ProjectIndex {
                path: crate::memory::files::project_display_path(&project.scope.id),
                omitted: project.omitted,
            }),
        })
    }

    async fn lifecycle(
        &self,
        ids: &[String],
        cancel: &CancellationToken,
    ) -> std::result::Result<Vec<core_memory::RecordLifecycle>, core_memory::MemoryError> {
        if cancel.is_cancelled() {
            return Err(core_memory::MemoryError::new(
                core_memory::MemoryErrorKind::Cancelled,
                ErrorKind::Canceled.message().into(),
            ));
        }
        self.record_lifecycles(ids)
            .map_err(binding_lifecycle::memory_error)
    }

    fn close(&self) -> std::result::Result<(), core_memory::MemoryError> {
        self.release();
        Ok(())
    }
}

pub(in crate::memory) fn core_record(record: Record, standing: bool) -> core_memory::Record {
    core_memory::Record {
        id: record.id,
        revision: Some(record.revision.to_string()),
        scope: core_memory::Scope {
            namespace: record.scope.namespace,
            id: record.scope.id,
        },
        topic: record.labels.first().unwrap_or(&record.kind).clone(),
        kind: record.kind,
        key: record.key,
        text: record.text,
        standing,
        in_project_file: false,
    }
}
