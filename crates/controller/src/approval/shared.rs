//! The shared-approval check a frontend runs before it asks a human.

use tokio_util::sync::CancellationToken;

use super::{ApprovalDecision, ApprovalRequest};
use crate::Controller;

/// The result of looking up the shared approval record of a turn's approval
/// request.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // one short-lived value per approval request
pub enum SharedApproval {
    /// The approval service has no record for the request id in this
    /// session's scope. The frontend asks a human without a shared record.
    Absent,
    /// The record reached an outcome without a human answer: `Allow` when it
    /// is approved, `Cancelled` when the cancellation token fired and the
    /// record was not approved, otherwise `Deny`. A failed wait also maps to
    /// `Deny`.
    Decided(ApprovalDecision),
    /// The record is pending for a human. The frontend asks a human and
    /// carries this record, in the state `wait_actionable` returned.
    AwaitingHuman(otto_core::approval::Request),
}

impl Controller {
    /// Looks up the shared approval record of `request` and waits until it is
    /// decided or needs a human. The service calls are
    /// `approval_service().get(...)` in this session's scope, then
    /// `wait_actionable(...)` with the record's own scope.
    pub async fn resolve_shared_approval(
        &self,
        request: &ApprovalRequest,
        cancel: &CancellationToken,
    ) -> SharedApproval {
        let scope = self.approval_scope();
        let Ok(shared) = self.approval_service().get(
            &request.approval_id,
            &scope.workspace,
            Some(&scope.session_id),
        ) else {
            return SharedApproval::Absent;
        };
        let shared = match self
            .approval_service()
            .wait_actionable(&shared.id, &shared.scope, cancel)
            .await
        {
            Ok(shared) => shared,
            Err(_) => return SharedApproval::Decided(ApprovalDecision::Deny),
        };
        if shared.is_human_pending() {
            return SharedApproval::AwaitingHuman(shared);
        }
        SharedApproval::Decided(match shared.state {
            otto_core::approval::State::Approved => ApprovalDecision::Allow,
            _ if cancel.is_cancelled() => ApprovalDecision::Cancelled,
            _ => ApprovalDecision::Deny,
        })
    }
}
