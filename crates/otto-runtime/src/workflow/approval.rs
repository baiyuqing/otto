//! Workflow owns the transactional request/step/result receipt and DAG resume.
use super::{ApprovalRequest, Controller};
use crate::approval::{Domain, Error, Proposal, Result, Service, digest};
use otto_core::approval::{Authority, Kind, Request, State, Subject};
use std::collections::HashSet;
use std::sync::{Arc, Weak};
pub struct Adapter {
    pub controller: Weak<Controller>,
}
impl Domain for Adapter {
    /// The gate prompt of a pending workflow request. A request that is no
    /// longer pending (answered, or canceled with its step) is a conflict, so
    /// the approval service supersedes its pending request instead of
    /// presenting a gate nobody can answer.
    fn details(&self, request: &Request) -> Result<String> {
        let ctrl = self.controller.upgrade().ok_or(Error::Unavailable)?;
        let pending = ctrl
            .approval_request(&request.subject.id)
            .map_err(|_| Error::Unavailable)?;
        if pending.run_id != request.scope.run_id {
            return Err(Error::Unauthorized);
        }
        if pending.status != "pending" {
            return Err(Error::Conflict);
        }
        Ok(pending.prompt)
    }
    fn apply(&self, request: &Request) -> Result<()> {
        let ctrl = self.controller.upgrade().ok_or(Error::Unavailable)?;
        let pending = ctrl
            .approval_request(&request.subject.id)
            .map_err(|_| Error::Unavailable)?;
        if pending.run_id != request.scope.run_id
            || digest(&pending.prompt) != request.subject.version
        {
            return Err(Error::Conflict);
        }
        ctrl.respond_authorized(&pending.id, request.state == State::Approved)
            .map(|_| ())
            .map_err(|_| Error::Conflict)
    }
}
pub fn publish(service: &Service, workspace: &str, request: &ApprovalRequest) -> Result<Request> {
    service.create(Proposal {
        kind: Kind::Authorization,
        authority: Authority::Consent,
        scope: otto_core::approval::Scope {
            workspace: workspace.into(),
            session_id: String::new(),
            task_id: String::new(),
            run_id: request.run_id.clone(),
        },
        subject: Subject {
            tool_call_id: String::new(),
            source: "workflow".into(),
            id: request.id.clone(),
            version: digest(&request.prompt),
            details: request.prompt.clone(),
        },
        title: format!("Approve workflow step {}?", request.step_id),
        reason: "Continue the dependent workflow steps.".into(),
        persistent: false,
        blocking: false,
        expires_at: None,
    })
}
impl Controller {
    /// Registers the workflow domain and reconciles the approval service with
    /// the stored gates: a pending service request whose workflow request is
    /// no longer pending is superseded, and each pending request of a run
    /// that has not ended is published.
    pub(crate) fn attach_approvals(
        self: &Arc<Self>,
        service: &Arc<Service>,
    ) -> std::result::Result<(), String> {
        *self
            .approval_service
            .lock()
            .map_err(|_| "workflow runtime unavailable")? = Some(Arc::downgrade(service));
        service
            .register_domain(
                &self.workspace,
                "workflow",
                Arc::new(Adapter {
                    controller: Arc::downgrade(self),
                }),
            )
            .map_err(|e| e.to_string())?;
        self.reconcile_approvals(service)
    }

    pub(crate) fn reconcile_approvals(
        &self,
        service: &Arc<Service>,
    ) -> std::result::Result<(), String> {
        let mut pending = Vec::new();
        for run in self
            .list()
            .map_err(|error| format!("workflow runs unavailable: {}", error.message()))?
        {
            if run.status.is_final() {
                continue;
            }
            for request in self.requests(&run.id).map_err(|error| {
                format!(
                    "workflow approval requests unavailable: {}",
                    error.message()
                )
            })? {
                if request.status == "pending" {
                    pending.push(request);
                }
            }
        }
        let live: HashSet<&str> = pending.iter().map(|request| request.id.as_str()).collect();
        service
            .supersede_pending(&self.workspace, "workflow", |request| {
                !live.contains(request.subject.id.as_str())
            })
            .map_err(|e| e.to_string())?;
        for request in &pending {
            publish(service, &self.workspace, request).map_err(|e| e.to_string())?;
        }
        service
            .apply_available(&self.workspace)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn approval_request(
        &self,
        id: &str,
    ) -> std::result::Result<ApprovalRequest, super::Error> {
        let request = self
            .store
            .request(id)?
            .ok_or_else(|| super::Error::not_found("approval request not found"))?;
        self.get(&request.run_id)?;
        Ok(request)
    }
}
