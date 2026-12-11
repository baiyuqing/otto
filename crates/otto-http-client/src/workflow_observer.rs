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
    ) -> Result<otto_runtime::workflow::observer::RunList, Error> {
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
    ) -> Result<Option<otto_runtime::workflow::observer::RunDetail>, Error> {
        if is_unaddressable(run) {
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

    /// One step of a run with its prompt, attempts and events; `Ok(None)` when
    /// the server answers 404 `workflow_step_not_found`. Both ids are
    /// untrusted and each is sent as one percent-encoded path segment.
    pub async fn workflow_observer_step(
        &self,
        workspace: Option<&str>,
        run: &str,
        step: &str,
    ) -> Result<Option<otto_runtime::workflow::observer::StepDetail>, Error> {
        if is_unaddressable(run) || is_unaddressable(step) {
            return Ok(None);
        }
        let mut request = self.http.get(format!(
            "{BASE}/v1/observer/workflows/{}/steps/{}",
            percent_encode_segment(run),
            percent_encode_segment(step)
        ));
        if let Some(workspace) = workspace {
            request = request.query(&[("workspace", workspace)]);
        }
        match self.send(request).await {
            Ok(response) => Ok(Some(decode(response).await?)),
            Err(Error::Http {
                status: 404, code, ..
            }) if code == "workflow_step_not_found" => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The bounded transcript of one attempt of a step (`attempt` `None`: the
    /// current attempt); `Ok(None)` when the server answers 404
    /// `workflow_step_not_found` or `workflow_attempt_not_found`. Both ids are
    /// untrusted and each is sent as one percent-encoded path segment.
    pub async fn workflow_observer_transcript(
        &self,
        workspace: Option<&str>,
        run: &str,
        step: &str,
        attempt: Option<u32>,
    ) -> Result<Option<otto_runtime::workflow::observer::StepTranscript>, Error> {
        if is_unaddressable(run) || is_unaddressable(step) {
            return Ok(None);
        }
        let mut request = self.http.get(format!(
            "{BASE}/v1/observer/workflows/{}/steps/{}/transcript",
            percent_encode_segment(run),
            percent_encode_segment(step)
        ));
        if let Some(workspace) = workspace {
            request = request.query(&[("workspace", workspace)]);
        }
        if let Some(attempt) = attempt {
            request = request.query(&[("attempt", attempt)]);
        }
        match self.send(request).await {
            Ok(response) => Ok(Some(decode(response).await?)),
            Err(Error::Http {
                status: 404, code, ..
            }) if code == "workflow_step_not_found" || code == "workflow_attempt_not_found" => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Run events with `seq > after`, ascending; `limit` defaults to 200 on the
    /// server and may not exceed it. `Ok(None)` when the server answers 404
    /// `workflow_run_not_found`.
    pub async fn workflow_observer_events(
        &self,
        workspace: Option<&str>,
        run: &str,
        after: i64,
        limit: Option<usize>,
    ) -> Result<Option<otto_runtime::workflow::observer::EventPage>, Error> {
        if is_unaddressable(run) {
            return Ok(None);
        }
        let mut request = self
            .http
            .get(format!(
                "{BASE}/v1/observer/workflows/{}/events",
                percent_encode_segment(run)
            ))
            .query(&[("after", after)]);
        if let Some(workspace) = workspace {
            request = request.query(&[("workspace", workspace)]);
        }
        if let Some(limit) = limit {
            request = request.query(&[("limit", limit)]);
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

/// URL parsing resolves `.` and `..` segments even when percent-encoded, and
/// an empty segment names another route. No stored id is one of them.
fn is_unaddressable(id: &str) -> bool {
    matches!(id, "" | "." | "..")
}
