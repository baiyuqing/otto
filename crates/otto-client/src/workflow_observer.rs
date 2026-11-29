//! Session-scoped, read-only persisted workflow projections.
use super::*;

impl Client {
    /// Bounded read-only workflow history for the session's admitted workspace.
    /// `selected` is a run id, encoded as a query parameter, never a route path.
    pub async fn workflow_observer(
        &self,
        session: &str,
        selected: Option<&str>,
    ) -> Result<otto::workflow::observer::Snapshot, Error> {
        let mut request = self
            .http
            .get(format!("{BASE}/v1/sessions/{session}/workflows/observer"));
        if let Some(selected) = selected {
            request = request.query(&[("selected", selected)]);
        }
        decode(self.send(request).await?).await
    }

    /// Counts running and approval-waiting workflows without loading details.
    pub async fn workflow_activity(
        &self,
        session: &str,
    ) -> Result<otto::workflow::observer::Activity, Error> {
        let response = self
            .send(
                self.http
                    .get(format!("{BASE}/v1/sessions/{session}/workflows/activity")),
            )
            .await?;
        decode(response).await
    }
}
