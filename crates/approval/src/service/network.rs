//! Explicit network grant choices on an otherwise one-time authorization.

use super::{Actor, Choice, Error, Kind, Request, Result, Scope, Service, State};
use otto_config::sandbox::valid_destination;
use otto_core::approval::Authority;

const SESSION: (&str, &str, &str) = ("network_session", "session", "Allow for this session");
const ALWAYS: (&str, &str, &str) = ("network_always", "persistent", "Always allow");

pub(super) fn add_choices(request: &mut Request) {
    if offers_network_scopes(request) {
        request.options[0].label = "Allow once".into();
        request.options.splice(
            1..1,
            [SESSION, ALWAYS].map(|(id, scope, label)| Choice {
                id: id.into(),
                scope: scope.into(),
                label: label.into(),
            }),
        );
    }
}

fn offers_network_scopes(request: &Request) -> bool {
    if request.kind != Kind::Authorization
        || request.subject.source != "sandbox"
        || request.authority != Authority::Consent
        || request.persistent
    {
        return false;
    }
    #[derive(serde::Deserialize)]
    struct Details {
        network_scopes: bool,
        network_destination: String,
    }
    serde_json::from_str::<Details>(&request.subject.details).is_ok_and(|details| {
        details.network_scopes && valid_destination(&details.network_destination)
    })
}

fn option_scope(option: &str) -> Option<&'static str> {
    match option {
        id if id == SESSION.0 => Some(SESSION.1),
        id if id == ALWAYS.0 => Some(ALWAYS.1),
        _ => None,
    }
}

fn valid_selection(request: &Request, option: &str, scope: &str) -> bool {
    if !offers_network_scopes(request) {
        return false;
    }
    let mut choices = request.options.iter().filter(|choice| choice.id == option);
    choices.next().is_some_and(|choice| choice.scope == scope) && choices.next().is_none()
}

fn human_provenance(identity: &str, transport: &str) -> bool {
    !identity.trim().is_empty()
        && !transport.trim().is_empty()
        && !matches!(identity, "approval-policy" | "isolated-reviewer")
        && !matches!(
            transport,
            "auto-review" | "approval-rule" | "yolo-mode" | "bounded-authority" | "never-policy"
        )
}

// A scoped decision must have been offered in the persisted request. Once
// recorded, application and superseding may carry it forward, but not amend it.
pub(crate) fn check_commit(expected: &Request, next: &Request, automatic: bool) -> Result<()> {
    if expected
        .decision
        .as_ref()
        .is_some_and(|decision| option_scope(&decision.option_id).is_some())
        && expected.decision != next.decision
    {
        return Err(Error::Conflict);
    }
    if let Some(decision) = &next.decision
        && let Some(scope) = option_scope(&decision.option_id)
        && (automatic
            || (expected.decision != next.decision
                && (expected.state != State::Pending
                    || expected.decision.is_some()
                    || next.state != State::Approved))
            || !human_provenance(&decision.actor, &decision.transport)
            || !valid_selection(expected, &decision.option_id, scope)
            || !valid_selection(next, &decision.option_id, scope))
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

impl Service {
    /// Records an explicitly selected extended network grant from an admitted human handler.
    /// One-time approval and rejection must use [`Service::decide`].
    pub fn decide_network(
        &self,
        id: &str,
        scope: &Scope,
        revision: u64,
        option: &str,
        actor: &Actor,
    ) -> Result<Request> {
        let option_scope = option_scope(option).ok_or(Error::Invalid("invalid network option"))?;
        if !human_provenance(&actor.identity, &actor.transport) {
            return Err(Error::Invalid("invalid network decision provenance"));
        }
        self.mutate(id, scope, |request| {
            if !valid_selection(request, option, option_scope) {
                return Err(Error::Conflict);
            }
            Self::record_selected_decision(
                request,
                revision,
                option,
                State::Approved,
                "",
                actor,
                false,
            )
        })
    }
}

#[cfg(test)]
mod tests;
