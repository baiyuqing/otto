//! Small public items of the crate root: fork failure text, `/permissions`
//! policy parsing, thinking validation, the presentation origin guard and the
//! admission debug form.

use super::*;
use crate::{
    ForkFailure, PermissionsChange, PresentationOriginGuard, parse_permissions_command,
    validate_thinking_arg,
};
use otto_core::approval::{ApprovalPolicy, ApprovalReviewer, ApprovalSettings};

#[test]
fn a_fork_failure_displays_its_message_only() {
    assert_eq!(
        ForkFailure::InvalidPoint("entry e1 is not a user prompt".into()).to_string(),
        "entry e1 is not a user prompt"
    );
    assert_eq!(
        ForkFailure::Failed("the fork could not be written".into()).to_string(),
        "the fork could not be written"
    );
}

#[test]
fn policy_on_request_keeps_the_current_reviewer() {
    let current = ApprovalSettings {
        policy: ApprovalPolicy::Never,
        reviewer: ApprovalReviewer::User,
        ..ApprovalSettings::default()
    };
    assert_eq!(
        parse_permissions_command("policy on_request", current),
        Ok(Some(PermissionsChange::Settings(
            ApprovalPolicy::OnRequest,
            ApprovalReviewer::User
        )))
    );
}

#[test]
fn thinking_accepts_the_documented_levels_and_rejects_others() {
    for level in [
        "", "unset", "default", "low", "medium", "high", "xhigh", "max",
    ] {
        assert_eq!(validate_thinking_arg(level), Ok(()), "{level:?}");
    }
    for level in ["extreme", "HIGH", " low"] {
        assert_eq!(
            validate_thinking_arg(level),
            Err("thinking must be one of unset, low, medium, high, xhigh, max".to_string()),
            "{level:?}"
        );
    }
}

#[test]
fn the_presentation_origin_guard_clears_the_origin_when_dropped() {
    let origin = Arc::new(otto_session::origin::TurnOrigin::default());
    origin.set(Some(otto_session::origin::Origin::terminal()));
    let guard = PresentationOriginGuard(Arc::clone(&origin));
    assert_eq!(origin.get(), Some(otto_session::origin::Origin::terminal()));
    drop(guard);
    assert_eq!(origin.get(), None);
}

#[tokio::test]
async fn an_admission_debug_form_names_its_generation() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    let admission = controller.begin_operation().unwrap();
    assert_eq!(
        format!("{admission:?}"),
        format!("Admission {{ generation: {} }}", admission.generation)
    );
    assert!(admission.generation >= 1);
}
