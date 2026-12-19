use super::*;
use otto_core::approval::{Authority, Subject};
use std::sync::Mutex;

struct TestStore {
    request: Mutex<Option<Request>>,
    events: Mutex<Vec<Change>>,
    /// A request another writer commits just before the next commit.
    race: Mutex<Option<Request>>,
}
impl ApprovalStore for TestStore {
    fn mode(&self, _: &Scope) -> Result<Option<ApprovalMode>> {
        Ok(Some(ApprovalMode::Manual))
    }
    fn set_mode(&self, _: &Scope, _: ApprovalMode) -> Result<()> {
        Ok(())
    }
    fn create(&self, _: &str, request: &Request) -> Result<(Request, bool)> {
        *self.request.lock().unwrap() = Some(request.clone());
        Ok((request.clone(), true))
    }
    fn load(&self, _: &str) -> Result<Request> {
        self.request.lock().unwrap().clone().ok_or(Error::NotFound)
    }
    fn visible(&self, _: &str, workspace: &str, _: Option<&str>) -> Result<bool> {
        Ok(workspace == "/w")
    }
    fn pending(&self) -> Result<Vec<Request>> {
        Ok(vec![])
    }
    fn applications(&self, _: &str) -> Result<Vec<Request>> {
        Ok(vec![])
    }
    fn snapshot(&self, _: &str, _: Option<&str>) -> Result<Snapshot> {
        Ok(Snapshot {
            requests: vec![],
            cursor: 0,
        })
    }
    fn events(&self, _: &str, _: Option<&str>, _: i64) -> Result<Vec<Change>> {
        Ok(self.events.lock().unwrap().clone())
    }
    fn claim(&self, _: &str) -> Result<Option<Claim>> {
        Ok(None)
    }
    fn take_claim(&self, _: &str, _: &Claim, _: &Claim) -> Result<bool> {
        Ok(false)
    }
    fn commit(
        &self,
        expected: &Request,
        next: &Request,
        _: ClaimChange,
        _: bool,
    ) -> Result<Request> {
        let mut current = self.request.lock().unwrap();
        if let Some(other) = self.race.lock().unwrap().take() {
            *current = Some(other);
        }
        if current.as_ref() != Some(expected) {
            return Err(Error::Conflict);
        }
        *current = Some(next.clone());
        self.events.lock().unwrap().push(Change {
            sequence: 1,
            request: next.clone(),
        });
        Ok(next.clone())
    }
}

#[test]
fn injected_store_keeps_revision_and_human_authority_in_the_service() {
    let store = Arc::new(TestStore {
        request: Mutex::new(None),
        events: Mutex::new(vec![]),
        race: Mutex::new(None),
    });
    let service = Service::from_store(store.clone()).unwrap();
    let request = service
        .create(Proposal {
            kind: Kind::Confirmation,
            authority: Authority::Consent,
            scope: Scope {
                workspace: "/w".into(),
                session_id: "s".into(),
                task_id: String::new(),
                run_id: String::new(),
            },
            subject: Subject {
                tool_call_id: String::new(),
                source: "conversation".into(),
                id: "plan".into(),
                version: "1".into(),
                details: "review".into(),
            },
            title: "Review".into(),
            reason: "scope".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .unwrap();
    let actor = Actor::local("test");
    assert!(matches!(
        service.decide(&request.id, &request.scope, 2, true, "", &actor),
        Err(Error::Conflict)
    ));
    let mut foreign = request.scope.clone();
    foreign.workspace = "/foreign".into();
    assert!(matches!(
        service.decide(&request.id, &foreign, 1, true, "", &actor),
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        service.decide(
            &request.id,
            &request.scope,
            1,
            true,
            "",
            &Actor {
                identity: String::new(),
                transport: "model".into()
            }
        ),
        Err(Error::Invalid(_))
    ));
    assert!(store.events.lock().unwrap().is_empty());
    let approved = service
        .decide(&request.id, &request.scope, 1, true, "", &actor)
        .unwrap();
    assert_eq!(approved.state, State::Approved);
    assert_eq!(approved.decision.unwrap().actor, "local-user");
    assert_eq!(store.events.lock().unwrap().len(), 1);
}

fn stored() -> (Arc<TestStore>, Service, Request) {
    let store = Arc::new(TestStore {
        request: Mutex::new(None),
        events: Mutex::new(vec![]),
        race: Mutex::new(None),
    });
    let service = Service::from_store(store.clone()).unwrap();
    let request = service
        .create(Proposal {
            kind: Kind::Authorization,
            authority: Authority::Boundary,
            scope: Scope {
                workspace: "/w".into(),
                session_id: "s".into(),
                task_id: String::new(),
                run_id: String::new(),
            },
            subject: Subject {
                tool_call_id: String::new(),
                source: "fixture".into(),
                id: "operation".into(),
                version: "1".into(),
                details: "fixture operation".into(),
            },
            title: "Run fixture operation".into(),
            reason: "scope".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .unwrap();
    assert_eq!(request.state, State::Pending);
    (store, service, request)
}

#[test]
fn decision_expires_a_request_only_when_its_expiry_has_passed() {
    let (_, _, request) = stored();
    let actor = Actor::local("test");
    let now = Utc::now().timestamp();
    let mut future = request.clone();
    future.expires_at = Some(now + 3600);
    assert!(Service::record_decision(&mut future, 1, true, "", &actor, false).unwrap());
    assert_eq!(future.state, State::Approved);
    assert_eq!(future.decision.unwrap().option_id, "approve");
    let mut past = request.clone();
    past.expires_at = Some(now - 1);
    assert!(Service::record_decision(&mut past, 1, true, "", &actor, false).unwrap());
    assert_eq!(past.state, State::Expired);
    assert!(past.decision.is_none());
}

#[test]
fn decision_claim_requires_an_unstarted_authorization() {
    let (_, _, request) = stored();
    let actor = Actor::local("test");
    let mut confirmation = request.clone();
    confirmation.kind = Kind::Confirmation;
    assert_eq!(confirmation.application, ApplicationState::NotStarted);
    assert!(matches!(
        Service::record_decision(&mut confirmation, 1, true, "", &actor, true),
        Err(Error::Conflict)
    ));
    assert_eq!(confirmation.state, State::Pending);
    let mut not_required = request.clone();
    not_required.application = ApplicationState::NotRequired;
    assert!(matches!(
        Service::record_decision(&mut not_required, 1, true, "", &actor, true),
        Err(Error::Conflict)
    ));
    let mut claimed = request.clone();
    assert!(Service::record_decision(&mut claimed, 1, true, "", &actor, true).unwrap());
    assert_eq!(claimed.state, State::Approved);
    assert_eq!(claimed.application, ApplicationState::Applying);
}

#[test]
fn application_start_is_refused_only_for_an_expired_approval() {
    let (store, service, request) = stored();
    let now = Utc::now().timestamp();
    let start = |state: State, expiry: i64| {
        let mut decided = request.clone();
        decided.state = state;
        decided.expires_at = Some(expiry);
        *store.request.lock().unwrap() = Some(decided);
        service.application(
            &request.id,
            &request.scope,
            ApplicationState::NotStarted,
            ApplicationState::Applying,
            "",
        )
    };
    assert!(matches!(
        start(State::Approved, now - 1),
        Err(Error::Conflict)
    ));
    assert_eq!(
        start(State::Approved, now + 3600).unwrap().application,
        ApplicationState::Applying
    );
    // A rejection is delivered to the domain even after the expiry.
    assert_eq!(
        start(State::Rejected, now - 1).unwrap().application,
        ApplicationState::Applying
    );
}

#[test]
fn mutation_retries_after_a_concurrent_commit() {
    let (store, service, request) = stored();
    let mut concurrent = request.clone();
    concurrent.application_error = "written by another process".into();
    *store.race.lock().unwrap() = Some(concurrent);
    let approved = service
        .decide(&request.id, &request.scope, 1, true, "", &Actor::local("t"))
        .unwrap();
    assert_eq!(approved.state, State::Approved);
    assert_eq!(approved.application_error, "written by another process");
    assert_eq!(store.events.lock().unwrap().len(), 1);
}
