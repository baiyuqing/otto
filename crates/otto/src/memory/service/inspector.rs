//! Read-only inspector operations over the built-in memory repository.

use otto_core::agent::memory::RecordLifecycle;

use crate::memory::{ListRequest, RecordPage, RecordRef, Result};

use super::Service;

impl Service {
    pub(crate) fn workspace_inventory(
        &self,
        request: &ListRequest,
        selected: &[RecordRef],
    ) -> Result<(RecordPage, Vec<RecordLifecycle>)> {
        self.ready()?.workspace_inventory(request, selected)
    }

    pub(crate) fn workspace_detail(
        &self,
        reference: &RecordRef,
        revision: &str,
    ) -> Result<Option<String>> {
        self.ready()?.workspace_detail(reference, revision)
    }
}
