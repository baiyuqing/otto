//! Memory retraction notices for a compaction summary request.

use std::collections::BTreeSet;

use otto_transcript::MemoryRecordRef;

impl<
    P: otto_core::provider::Provider,
    T: otto_core::tool::ToolExecutor,
    S: otto_transcript::Session,
> super::Agent<P, T, S>
{
    /// The retired records among `references`, as the notices the summary
    /// request carries so the summarizer drops statements derived from them.
    /// Without a memory binding there are none; a lifecycle failure is a
    /// memory warning and compacts without retractions.
    pub(super) async fn compaction_retractions(
        &self,
        references: &[MemoryRecordRef],
        emit: super::EventSink<'_>,
        control: &dyn otto_core::operation::OperationControl,
    ) -> Vec<crate::memory_retraction::RetractionNotice> {
        let Some(binding) = &self.options.memory else {
            return Vec::new();
        };
        let ids: Vec<String> = references
            .iter()
            .map(|reference| reference.id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Vec::new();
        }
        match binding.lifecycle(&ids, control.cancellation_token()).await {
            Ok(lifecycle) => {
                crate::memory_retraction::select_retraction_notices(references, &lifecycle)
            }
            Err(error) => {
                emit(super::Event::MemoryWarning {
                    message: error.to_string(),
                });
                Vec::new()
            }
        }
    }
}
