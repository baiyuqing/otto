//! Read-only workflow definition summaries for the attached TUI.

use super::*;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WorkflowDefinitionSummary {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WorkflowDefinitions {
    pub definitions: Vec<WorkflowDefinitionSummary>,
    pub diagnostic_count: usize,
}

impl Client {
    /// Lists sanitized names and descriptions in the session's workspace.
    pub async fn workflow_definitions(
        &self,
        session_id: &str,
    ) -> Result<WorkflowDefinitions, Error> {
        let response = self
            .send(self.http.get(format!(
                "{BASE}/v1/sessions/{session_id}/workflow-definitions"
            )))
            .await?;
        decode(response).await
    }
}
