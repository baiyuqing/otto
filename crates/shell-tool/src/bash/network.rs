//! Only a recorded human choice can extend a Bash network grant. Never read a
//! duration from command arguments, review feedback or shell output.
use super::*;
use otto_config_store::sandbox_edit::{amend_network_destination, revert_sandbox_config};
use otto_core::approval::{ApplicationState, Authority, State};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct SessionGrants {
    closed: bool,
    entries: BTreeSet<String>,
}

impl NetworkGrants {
    fn grant(&self, destination: &str) -> Result<(), String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "session grants unavailable")?;
        if state.closed {
            return Err("session closed".into());
        }
        state.entries.insert(destination.to_owned());
        Ok(())
    }

    pub(super) fn contains(&self, destination: &str) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| s.entries.contains(destination))
    }

    pub fn list(&self) -> Vec<String> {
        self.state
            .lock()
            .map(|s| s.entries.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn revoke(&self, destination: &str) -> bool {
        self.state
            .lock()
            .is_ok_and(|mut s| s.entries.remove(destination))
    }

    pub fn close(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.entries.clear();
            s.closed = true;
        }
    }
}

impl BashTool {
    pub fn with_network_grants(mut self, grants: Arc<NetworkGrants>) -> Self {
        self.network_grants = Some(grants);
        self
    }

    pub(super) async fn apply_network_choice(
        &self,
        args: &BashArgs,
        request: &otto_core::approval::Request,
    ) -> Result<(), String> {
        let choice = request
            .decision
            .as_ref()
            .ok_or("missing network decision")?
            .option_id
            .as_str();
        if choice == "approve" {
            return Ok(());
        }
        let destination = &args.sandbox_network_destination;
        let details: serde_json::Value = serde_json::from_str(&request.subject.details)
            .map_err(|_| "invalid network approval")?;
        let (session_id, approvals) = self
            .approvals
            .as_ref()
            .ok_or("network approval unavailable")?;
        let grants = self
            .network_grants
            .as_ref()
            .ok_or("session grants unavailable")?;
        let (config, control) = self
            .grant_control
            .as_ref()
            .ok_or("network control unavailable")?;
        if request.state != State::Approved
            || !matches!(
                request.application,
                ApplicationState::Applying | ApplicationState::NotStarted
            )
            || request.scope.session_id != *session_id
            || request.subject.source != "sandbox"
            || request.authority != Authority::Consent
            || !request.options.iter().any(|o| o.id == choice)
            || details["network_scopes"] != true
            || details["network_destination"] != *destination
            || details["command"] != args.command
            || self.narrowed()
            || !matches!(choice, "network_session" | "network_always")
        {
            return Err("network decision does not match the approved operation".into());
        }
        let _guard = approvals.decision.lock().await;
        let excluded = self
            .excluded
            .as_ref()
            .is_some_and(|e| e.matches(&args.command));
        if self.network_grant(args, excluded).ok().flatten().as_deref()
            != Some(destination.as_str())
        {
            return Err("network policy changed before application".into());
        }
        if choice == "network_session" {
            return grants.grant(destination);
        }
        let expected = details["network_config_revision"]
            .as_str()
            .ok_or("missing approved config revision")?;
        let amendment = amend_network_destination(config, destination, true, Some(expected))?;
        if let Err(error) = control.reload().await {
            return Err(match revert_sandbox_config(config, &amendment) {
                Ok(()) => format!("{error}; network configuration rolled back"),
                Err(_) => format!("{error}; network configuration rollback failed"),
            });
        }
        Ok(())
    }
}
