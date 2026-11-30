//! Workspace-scoped, read-only persisted workflow projections.
use super::*;

impl Client {
    /// Newest-first run headers of the workspace (`None`: the startup
    /// workspace) with workspace-wide `running` and `waiting` counts. `limit`
    /// defaults to 100 on the server and may not exceed it; 0 returns counts only.
    pub async fn workflow_observer_runs(
        &self,
        workspace: Option<&str>,
        limit: Option<usize>,
    ) -> Result<otto::workflow::observer::RunList, Error> {
        let mut request = self.http.get(format!("{BASE}/v1/observer/workflows"));
        if let Some(workspace) = workspace {
            request = request.query(&[("workspace", workspace)]);
        }
        if let Some(limit) = limit {
            request = request.query(&[("limit", limit)]);
        }
        decode(self.send(request).await?).await
    }

    /// One run with its steps; `Ok(None)` when the server answers 404
    /// `workflow_run_not_found`. The run id is untrusted: it is sent as one
    /// percent-encoded path segment, never as part of the route.
    pub async fn workflow_observer_run(
        &self,
        workspace: Option<&str>,
        run: &str,
    ) -> Result<Option<otto::workflow::observer::RunDetail>, Error> {
        // URL parsing resolves `.` and `..` segments even when percent-encoded,
        // and an empty segment names the list route. No stored run id is one.
        if matches!(run, "" | "." | "..") {
            return Ok(None);
        }
        let mut request = self.http.get(format!(
            "{BASE}/v1/observer/workflows/{}",
            percent_encode_segment(run)
        ));
        if let Some(workspace) = workspace {
            request = request.query(&[("workspace", workspace)]);
        }
        match self.send(request).await {
            Ok(response) => Ok(Some(decode(response).await?)),
            Err(Error::Http {
                status: 404, code, ..
            }) if code == "workflow_run_not_found" => Ok(None),
            Err(error) => Err(error),
        }
    }
}
