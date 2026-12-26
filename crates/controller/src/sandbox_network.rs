//! Local management of exact destinations, not general domain rules or command approvals.
use super::*;
use otto_config_store::sandbox_edit::{amend_network_destination, revert_sandbox_config};

impl Controller {
    fn current_network_grants(&self) -> Result<Arc<otto_shell_tool::bash::NetworkGrants>, String> {
        let state = self.lock();
        if state.is_closed() {
            return Err(CLOSED.into());
        }
        Ok(state
            .current
            .as_ref()
            .ok_or(CLOSED)?
            .session
            .network_grants())
    }

    pub fn network_grants(&self) -> Result<String, String> {
        let grants = self.current_network_grants()?;
        let policy = self
            .sandbox
            .as_ref()
            .and_then(|control| control.network_policy())
            .ok_or("filtered network policy unavailable")?;
        let format_list = |entries: &[String]| {
            if entries.is_empty() {
                "none".to_owned()
            } else {
                entries.join(", ")
            }
        };
        Ok(format!(
            "Session: {}\nAlways (configuration): {}\nAllowed domains: {}\nDenied domains: {}\nUnknown domains: {}\nDeny rules take precedence. Session grants require ask mode.",
            format_list(&grants.list()),
            format_list(&policy.allowed_destinations),
            format_list(&policy.allowed_domains),
            format_list(&policy.denied_domains),
            policy.unknown_domain
        ))
    }

    pub async fn revoke_network_grant(
        &self,
        scope: &str,
        destination: &str,
    ) -> Result<String, String> {
        let _admission = self.begin_operation()?;
        if !otto_sandbox::network::valid_destination(destination) {
            return Err("expected a lowercase DNS host:port".into());
        }
        let grants = self.current_network_grants()?;
        let control = self.sandbox.as_ref().ok_or(SANDBOX_RELOAD_UNAVAILABLE)?;
        let policy = control
            .network_policy()
            .ok_or("filtered network policy unavailable")?;
        match scope {
            "session" => {
                if !grants.revoke(destination) {
                    return Err("session grant not found".into());
                }
            }
            "always" => {
                if !policy.allowed_destinations.iter().any(|d| d == destination) {
                    return Err("saved grant not found".into());
                }
                let path = &self.builder.config_path;
                let amendment = amend_network_destination(path, destination, false, None)?;
                if let Err(error) = control.reload().await {
                    return Err(match revert_sandbox_config(path, &amendment) {
                        Ok(()) => format!("{error}; network configuration rolled back"),
                        Err(_) => format!("{error}; network configuration rollback failed"),
                    });
                }
                if control
                    .network_policy()
                    .is_none_or(|p| p.allowed_destinations.iter().any(|d| d == destination))
                {
                    return Err(
                        "cannot confirm removal; check active and managed network policies".into(),
                    );
                }
            }
            _ => return Err("expected session or always".into()),
        }
        Ok(format!(
            "Removed {scope} grant for {destination} for future commands. Other grants and domain rules still apply."
        ))
    }
}
