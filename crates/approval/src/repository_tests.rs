//! Default `ApprovalStore` methods of a backend that implements only the
//! required ones: settings follow the mode, and every optional capability
//! reports itself unavailable or grants nothing.

use super::*;
use otto_core::approval::{ApprovalPolicy, ApprovalReviewer};

struct ModeOnly;

impl ApprovalStore for ModeOnly {
    fn mode(&self, _: &Scope) -> Result<Option<ApprovalMode>> {
        Ok(Some(ApprovalMode::Manual))
    }
    fn set_mode(&self, _: &Scope, _: ApprovalMode) -> Result<()> {
        Ok(())
    }
    fn create(&self, _: &str, _: &Request) -> Result<(Request, bool)> {
        Err(Error::Unavailable)
    }
    fn load(&self, _: &str) -> Result<Request> {
        Err(Error::NotFound)
    }
    fn visible(&self, _: &str, _: &str, _: Option<&str>) -> Result<bool> {
        Ok(false)
    }
    fn pending(&self) -> Result<Vec<Request>> {
        Ok(vec![])
    }
    fn applications(&self, _: &str) -> Result<Vec<Request>> {
        Ok(vec![])
    }
    fn snapshot(&self, _: &str, _: Option<&str>) -> Result<Snapshot> {
        Err(Error::Unavailable)
    }
    fn events(&self, _: &str, _: Option<&str>, _: i64) -> Result<Vec<Change>> {
        Ok(vec![])
    }
    fn claim(&self, _: &str) -> Result<Option<Claim>> {
        Ok(None)
    }
    fn take_claim(&self, _: &str, _: &Claim, _: &Claim) -> Result<bool> {
        Ok(false)
    }
    fn commit(&self, _: &Request, _: &Request, _: ClaimChange, _: bool) -> Result<Request> {
        Err(Error::Unavailable)
    }
}

fn scope() -> Scope {
    Scope {
        workspace: "/w".into(),
        session_id: "s".into(),
        task_id: String::new(),
        run_id: String::new(),
    }
}

fn request() -> Request {
    serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "id": "a1",
        "revision": 1,
        "kind": "authorization",
        "authority": "bounded",
        "scope": {"workspace": "/w", "session_id": "s"},
        "subject": {"source": "sandbox", "id": "operation", "version": "1", "details": "exact command"},
        "title": "Review fixture",
        "reason": "scope",
        "persistent": false,
        "blocking": true,
        "created_at": 100,
        "expires_at": null,
        "state": "pending",
        "decision": null,
        "application": "not_started",
        "application_error": ""
    }))
    .unwrap()
}

#[test]
fn default_settings_are_the_projection_of_the_stored_mode() {
    assert_eq!(
        ModeOnly.settings(&scope()).unwrap(),
        Some(ApprovalSettings {
            policy: ApprovalPolicy::OnRequest,
            reviewer: ApprovalReviewer::User,
            revision: 1,
        })
    );
}

#[test]
fn default_optional_writes_report_the_store_unavailable() {
    let settings = ApprovalSettings::from_mode(ApprovalMode::Auto);
    assert!(matches!(
        ModeOnly.set_settings(&scope(), 1, settings),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        ModeOnly.review_context(&scope(), "evidence", "policy"),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        ModeOnly.policy_config("/w", settings, "policy"),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        ModeOnly.managed_policy("/w", &otto_config::ApprovalConfig::default()),
        Err(Error::Unavailable)
    ));
}

#[test]
fn default_review_and_authorization_reads_grant_nothing() {
    assert_eq!(ModeOnly.review_snapshot(&scope()).unwrap(), None);
    assert_eq!(ModeOnly.review_denials(&scope(), "evidence").unwrap(), 0);
    assert!(!ModeOnly.authorization_current(&request()).unwrap());
    let lease = ReviewLease {
        owner: "process:review".into(),
        pid: 1,
        started: "2026-01-01T00:00:00Z".into(),
        expires_at: 200,
    };
    assert!(!ModeOnly.take_review_lease(&request(), &lease).unwrap());
}
