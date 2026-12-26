use super::*;
use crate::repository::ClaimChange;
use crate::service::application_tests::{current, decide, manual, proposal, scope};
use otto_core::approval::{ApprovalMode, Decision};

const DETAILS: &str = r#"{"network_destination":"code.example:443","network_scopes":true}"#;

fn network_proposal(id: &str) -> crate::Proposal {
    let mut proposal = proposal(id);
    proposal.authority = Authority::Consent;
    proposal.subject.source = "sandbox".into();
    proposal.subject.details = DETAILS.into();
    proposal
}

fn choose(service: &Service, request: &Request, option: &str) -> Result<Request> {
    service.decide_network(
        &request.id,
        &request.scope,
        request.revision,
        option,
        &Actor::local("test"),
    )
}

#[test]
fn only_eligible_requests_offer_extended_network_choices() {
    let service = manual(Service::in_memory().unwrap());
    let eligible = service.create(network_proposal("eligible")).unwrap();
    let choices: Vec<_> = eligible
        .options
        .iter()
        .map(|choice| (choice.id.as_str(), choice.scope.as_str()))
        .collect();
    assert_eq!(
        choices,
        [
            ("approve", "once"),
            ("network_session", "session"),
            ("network_always", "persistent"),
            ("reject", "once"),
        ]
    );
    let mut cases = ["kind", "source", "authority", "persistent"].map(network_proposal);
    cases[0].kind = Kind::Confirmation;
    cases[1].subject.source = "other".into();
    cases[2].authority = Authority::Boundary;
    cases[3].persistent = true;
    for proposal in cases {
        let request = service.create(proposal).unwrap();
        assert_eq!(request.options.len(), 2);
        assert!(matches!(
            choose(&service, &request, "network_session"),
            Err(Error::Conflict)
        ));
    }
    for (i, details) in [
        "not JSON",
        r#"{"network_scopes":true}"#,
        r#"{"network_destination":"code.example:443"}"#,
        r#"{"network_destination":"code.example:443","network_scopes":"true"}"#,
        r#"{"network_destination":"code.example:443","network_scopes":false}"#,
        r#"{"network_destination":443,"network_scopes":true}"#,
        r#"{"network_destination":"*.example:443","network_scopes":true}"#,
        r#"{"network_destination":"code.example:0","network_scopes":true}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let mut proposal = network_proposal(&format!("bad-details-{i}"));
        proposal.subject.details = details.into();
        assert_eq!(service.create(proposal).unwrap().options.len(), 2);
    }
}

#[test]
fn extended_choices_are_explicit_scoped_and_persisted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("approvals.db");
    let service = manual(Service::open(&path).unwrap());
    for (option, other) in [
        ("network_session", "network_always"),
        ("network_always", "network_session"),
    ] {
        let request = service.create(network_proposal(option)).unwrap();
        let mut wrong_scope = request.clone();
        wrong_scope.scope.run_id = "other".into();
        assert!(matches!(
            choose(&service, &wrong_scope, option),
            Err(Error::Unauthorized)
        ));
        let mut wrong_revision = request.clone();
        wrong_revision.revision += 1;
        assert!(matches!(
            choose(&service, &wrong_revision, option),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            choose(&service, &request, "approve"),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            service.decide_network(
                &request.id,
                &request.scope,
                request.revision,
                option,
                &Actor::local("yolo-mode")
            ),
            Err(Error::Invalid(_))
        ));
        let decided = choose(&service, &request, option).unwrap();
        assert_eq!(decided.state, State::Approved);
        assert!(!decided.persistent);
        assert_eq!(decided.decision.as_ref().unwrap().option_id, option);
        assert_eq!(choose(&service, &request, option).unwrap(), decided);
        assert!(matches!(
            choose(&service, &request, other),
            Err(Error::Conflict)
        ));
        assert!(matches!(
            service.decide(
                &request.id,
                &request.scope,
                request.revision,
                true,
                "",
                &Actor::local("test")
            ),
            Err(Error::Conflict)
        ));
        let reopened = Service::open(&path).unwrap();
        assert_eq!(current(&reopened, &request.id), decided);
        let changes = reopened
            .events(&request.scope.workspace, Some(&request.scope.session_id), 0)
            .unwrap();
        assert_eq!(
            changes
                .iter()
                .filter(|change| change.request == decided)
                .count(),
            1
        );
    }
}

#[test]
fn ordinary_and_automated_approvals_only_select_once() {
    let service = manual(Service::in_memory().unwrap());
    let request = service.create(network_proposal("once")).unwrap();
    assert_eq!(
        decide(&service, &request, true).decision.unwrap().option_id,
        "approve"
    );
    assert!(matches!(
        choose(&service, &request, "network_always"),
        Err(Error::Conflict)
    ));
    service.set_mode(&scope(), ApprovalMode::Yolo).unwrap();
    let request = service.create(network_proposal("automatic")).unwrap();
    let decision = request.decision.as_ref().unwrap();
    assert_eq!(decision.option_id, "approve");
    assert_eq!(decision.transport, "yolo-mode");
    assert!(matches!(
        choose(&service, &request, "network_session"),
        Err(Error::Conflict)
    ));
}

#[test]
fn persisted_choices_and_automatic_flag_are_checked_at_commit() {
    let service = manual(Service::in_memory().unwrap());
    let request = service.create(network_proposal("store-guard")).unwrap();
    let mut next = request.clone();
    next.state = State::Approved;
    next.decision = Some(Decision {
        option_id: "network_session".into(),
        feedback: String::new(),
        actor: "user".into(),
        transport: "test".into(),
        decided_at: super::super::Utc::now().timestamp(),
    });
    assert!(matches!(
        service
            .store
            .commit(&request, &next, ClaimChange::None, true),
        Err(Error::Conflict)
    ));

    let mut changed = request.clone();
    changed
        .options
        .retain(|choice| choice.id != "network_session");
    let changed = service
        .store
        .commit(&request, &changed, ClaimChange::None, false)
        .unwrap();
    assert!(matches!(
        choose(&service, &changed, "network_session"),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        service
            .store
            .commit(&changed, &next, ClaimChange::None, false),
        Err(Error::Conflict)
    ));
    assert_eq!(current(&service, &request.id), changed);
}
