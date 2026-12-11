//! Gate answers from human commands and the approval domain, and the
//! approval-service requests that follow the stored gate requests.

use super::*;
use crate::approval::Service;
use crate::workflow::approval::publish;

impl Controller {
    /// The attached approval service, when it still exists.
    pub(crate) fn attached_approvals(&self) -> Result<Option<Arc<Service>>, Error> {
        Ok(self
            .approval_service
            .lock()
            .map_err(|_| runtime_unavailable())?
            .as_ref()
            .and_then(std::sync::Weak::upgrade))
    }

    /// Answers a gate for a human command (`otto workflow approve|reject`,
    /// the workflow HTTP routes). With an approval service, the decision is
    /// recorded there and applied through the workflow domain, and an error
    /// is returned when the gate did not record the answer afterwards.
    pub async fn respond(self: &Arc<Self>, request_id: &str, approved: bool) -> Result<Run, Error> {
        let _operation = self.operation()?;
        let Some(service) = self.attached_approvals()? else {
            return self.respond_authorized(request_id, approved);
        };
        let domain = self.approval_request(request_id)?;
        let wanted = if approved { "approved" } else { "rejected" };
        if domain.status == wanted {
            return self.get(&domain.run_id);
        }
        if domain.status != "pending" {
            // Answering a request that is not pending would publish a new
            // approval that nobody can decide; the store gives the reason.
            return self.respond_authorized(request_id, approved);
        }
        let request = publish(&service, &self.workspace, &domain).map_err(approval_failure)?;
        let decided = service
            .decide(
                &request.id,
                &request.scope,
                request.revision,
                approved,
                "",
                &crate::approval::Actor::local("workflow-command"),
            )
            .map_err(approval_failure)?;
        let decided = service
            .finish_decision(decided)
            .await
            .map_err(approval_failure)?;
        let current = self.approval_request(request_id)?;
        if current.status != wanted {
            return Err(Error::conflict(format!(
                "workflow approval was decided but the gate did not record it: request {}, \
                 approval {:?}, application {:?}{}",
                current.status,
                decided.state,
                decided.application,
                if decided.application_error.is_empty() {
                    String::new()
                } else {
                    format!(": {}", decided.application_error)
                }
            )));
        }
        self.get(&domain.run_id)
    }

    /// Records the answer in the store, then acts on it. A rejection stops
    /// the run's driver only after the store recorded `canceling` (or
    /// `canceled` when no attempt runs): the driver records each stopped
    /// attempt as canceled, and the last one makes the run `canceled`.
    pub(crate) fn respond_authorized(
        self: &Arc<Self>,
        request_id: &str,
        approved: bool,
    ) -> Result<Run, Error> {
        let _operation = self.operation()?;
        let request = self
            .store
            .request(request_id)?
            .ok_or_else(|| Error::not_found("approval request not found"))?;
        self.get(&request.run_id)?;
        let (run_id, transition) = match self.store.respond(request_id, approved)? {
            GateAnswer::Repeated { run_id } => return self.get(&run_id),
            GateAnswer::Recorded { run_id, transition } => (run_id, transition),
        };
        if !approved {
            if let Ok(active) = self.active.lock()
                && let Some(active) = active.get(&run_id)
            {
                active.cancel.cancel();
            }
            self.retire_stale_gates(&run_id);
        }
        self.log_if_ended(&run_id, transition);
        if transition.after == RunStatus::Running {
            self.launch(run_id.clone())?;
        }
        self.get(&run_id)
    }

    /// Supersedes the approval-service requests of `run_id` whose workflow
    /// request is no longer pending. The store cancels a gate request in the
    /// transaction that moves its step out of `waiting`; it cannot reach the
    /// approval service, so the controller follows each such transaction with
    /// this call, and startup reconciliation repeats it for every run.
    pub(crate) fn retire_stale_gates(&self, run_id: &str) {
        let Ok(Some(service)) = self.attached_approvals() else {
            return;
        };
        let stale: HashSet<String> = match self.store.requests(run_id) {
            Ok(requests) => requests
                .into_iter()
                .filter(|request| request.status != "pending")
                .map(|request| request.id)
                .collect(),
            Err(_) => return,
        };
        if stale.is_empty() {
            return;
        }
        if let Err(error) = service.supersede_pending(&self.workspace, "workflow", |request| {
            stale.contains(&request.subject.id)
        }) {
            self.logger.warn(
                "workflow_gate_retire_failed",
                &[("run_id", run_id.to_string()), ("error", error.to_string())],
            );
        }
    }
}

pub(super) fn approval_failure(error: crate::approval::Error) -> Error {
    use crate::approval::Error as Approval;
    match error {
        Approval::Unavailable => Error::unavailable("workflow approval service unavailable"),
        Approval::CommitUnknown => {
            Error::unavailable("workflow approval commit is unknown; reconcile before retrying")
        }
        Approval::NotFound => Error::not_found("approval request not found"),
        Approval::Unauthorized => {
            Error::conflict("workflow approval is not permitted in this workspace")
        }
        Approval::Conflict => Error::conflict("workflow approval changed or was already decided"),
        Approval::Invalid(message) => Error::invalid(message),
    }
}
