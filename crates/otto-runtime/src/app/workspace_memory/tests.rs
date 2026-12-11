use otto_core::agent::memory::Scope as RecallScope;

use super::*;
use crate::memory::{ForgetRequest, Origin, Provenance, Record, RememberRequest, Service};

const BODY: &str = "synthetic project memory body";
const QUERY: &str = "synthetic private recall input";

#[tokio::test]
async fn native_live_recall_preserves_distinct_records_with_the_same_key() {
    use otto_core::agent::memory::live::RecallOutcome;

    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let controller =
        crate::fixtures::controller_with_memory(workspace.path(), sessions.path(), store.path())
            .await;
    let (service, user, workspace) = controller.memory_manager().unwrap();
    let titles = ["Use the small editor", "Keep workspace notes short"];
    for (scope, title) in [(user, titles[0]), (workspace, titles[1])] {
        service
            .remember(&RememberRequest {
                kind: if scope.namespace == "user" {
                    "preference"
                } else {
                    "fact"
                }
                .into(),
                key: "same-key".into(),
                text: format!("{title} — Synthetic local detail."),
                ..remember_request(&scope)
            })
            .unwrap();
    }
    let mut views = Vec::new();
    let mut events = Vec::new();
    // Provider completion is not needed for the local observation.
    let _ = controller
        .prompt_with_local_recall(
            QUERY,
            &mut |event| events.push(otto_core::wire::events::to_wire(&event)),
            &tokio_util::sync::CancellationToken::new(),
            Vec::new(),
            &mut |view| views.push(view),
        )
        .await;
    let [view] = views.as_slice() else {
        panic!("expected one recall display")
    };
    let RecallOutcome::Returned(rows) = &view.outcome else {
        panic!("expected recall records")
    };
    assert_eq!(rows.len(), 2);
    for title in titles {
        assert!(rows.iter().any(|row| {
            row.text
                .as_ref()
                .is_some_and(|text| text.title().starts_with(title))
        }));
    }
    let wire = serde_json::to_string(&events).unwrap();
    assert!(!wire.contains("Synthetic local detail"));
    assert!(
        !controller
            .history()
            .iter()
            .any(|message| message.text().contains("Synthetic local detail"))
    );
}

fn remember(service: &Service, scope: &Scope) -> Record {
    service
        .remember(&RememberRequest {
            scope: scope.clone(),
            kind: "note".into(),
            // A caller may set a key equal to the body. The page uses only ID.
            key: BODY.into(),
            text: BODY.into(),
            source: Provenance {
                origin: Some(Origin::Human),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap()
}

#[tokio::test]
async fn inventory_uses_workspace_scope_and_management_pagination() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let controller =
        crate::fixtures::controller_with_memory(workspace.path(), sessions.path(), store.path())
            .await;
    let (service, user, workspace) = controller.memory_manager().unwrap();
    for index in 0..=PAGE_SIZE {
        service
            .remember(&RememberRequest {
                key: format!("note-{index}"),
                ..remember_request(&workspace)
            })
            .unwrap();
    }
    remember(&service, &user);
    let other = Scope::new("workspace", "another-workspace");
    remember(&service, &other);
    service
        .remember(&RememberRequest {
            key: "second-other-note".into(),
            ..remember_request(&other)
        })
        .unwrap();

    let first = controller.workspace_memory_page(None).unwrap();
    assert_eq!(first.scope, workspace.id);
    assert_eq!(first.inventory_state, "ready");
    assert!(first.strategy.contains("not by keyword"));
    assert_eq!(first.rows.len(), PAGE_SIZE);
    assert_eq!(first.hidden_rows, 0);
    assert!(first.rows.iter().all(|row| row.label.contains("note-")));
    assert!(first.rows.iter().all(|row| row.status == NO_COMPARISON));
    assert!(first.recent.is_none());
    assert!(!format!("{first:?}").contains(BODY));

    let ordinary = service
        .list(&ListRequest {
            scopes: vec![workspace.clone()],
            limit: PAGE_SIZE,
            include_expired: true,
            ..Default::default()
        })
        .unwrap();
    assert!(
        first
            .rows
            .iter()
            .map(|row| &row.id)
            .eq(ordinary.records.iter().map(|row| &row.id))
    );
    assert_eq!(
        first.next_cursor.as_deref(),
        Some(ordinary.next_cursor.as_str())
    );
    let second = controller
        .workspace_memory_page(first.next_cursor.as_deref())
        .unwrap();
    assert_eq!(second.rows.len(), 1);
    assert!(second.next_cursor.is_none());
    assert!(!first.rows.iter().any(|row| row.id == second.rows[0].id));

    let foreign_cursor = service
        .list(&ListRequest {
            scopes: vec![other],
            limit: 1,
            include_expired: true,
            ..Default::default()
        })
        .unwrap()
        .next_cursor;
    assert!(!foreign_cursor.is_empty());
    assert!(
        controller
            .workspace_memory_page(Some(&foreign_cursor))
            .is_err()
    );
    let diagnostic = controller
        .workspace_memory_page(Some("private-cursor-input"))
        .unwrap_err();
    assert!(!diagnostic.contains("private-cursor-input"));
}

fn remember_request(scope: &Scope) -> RememberRequest {
    RememberRequest {
        scope: scope.clone(),
        kind: "note".into(),
        text: BODY.into(),
        source: Provenance {
            origin: Some(Origin::Human),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[tokio::test]
async fn detail_never_shows_other_scope_or_a_stale_record() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let controller =
        crate::fixtures::controller_with_memory(workspace.path(), sessions.path(), store.path())
            .await;
    let (service, user, workspace) = controller.memory_manager().unwrap();
    let first = remember(&service, &workspace);
    let user = remember(&service, &user);
    let other = remember(&service, &Scope::new("workspace", "another-workspace"));
    let page = controller.workspace_memory_page(None).unwrap();
    assert_eq!(page.rows[0].label, format!("note · {}", first.id));
    assert!(!format!("{page:?}").contains(BODY));
    assert_eq!(
        controller
            .workspace_memory_detail(&first.id, &first.revision.to_string())
            .unwrap()
            .as_deref(),
        Some(BODY)
    );
    for record in [&user, &other] {
        assert_eq!(
            controller
                .workspace_memory_detail(&record.id, &record.revision.to_string())
                .unwrap(),
            None
        );
    }
    let updated = service
        .remember(&RememberRequest {
            key: first.key.clone(),
            text: "replacement project note".into(),
            expected_revision: Some(first.revision),
            id: first.id.clone(),
            ..remember_request(&workspace)
        })
        .unwrap();
    assert_eq!(
        controller
            .workspace_memory_detail(&first.id, &first.revision.to_string())
            .unwrap(),
        None
    );
    assert_eq!(
        controller
            .workspace_memory_detail(&updated.id, &updated.revision.to_string())
            .unwrap()
            .as_deref(),
        Some("replacement project note")
    );
    service
        .forget(&ForgetRequest {
            reference: RecordRef {
                scope: workspace,
                id: updated.id.clone(),
            },
            expected_revision: updated.revision,
            purge_backups: false,
            confirm_purge: false,
        })
        .unwrap();
    assert_eq!(
        controller
            .workspace_memory_detail(&updated.id, &updated.revision.to_string())
            .unwrap(),
        None
    );
    assert!(
        controller
            .workspace_memory_page(None)
            .unwrap()
            .rows
            .is_empty()
    );
}

#[tokio::test]
async fn disabled_and_unavailable_are_not_empty_inventories() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    let disabled = controller.workspace_memory_page(None).unwrap();
    assert_eq!(disabled.inventory_state, "disabled");
    assert!(disabled.rows.is_empty());
    assert!(disabled.recent.is_none());
    assert_eq!(
        controller.workspace_memory_detail("record", "1").unwrap(),
        None
    );
    controller.close().unwrap();
    let unavailable = controller.workspace_memory_page(None).unwrap();
    assert_eq!(unavailable.inventory_state, "unavailable");
    assert_eq!(
        controller.workspace_memory_detail("record", "1").unwrap(),
        None
    );
}

#[tokio::test]
async fn external_backend_is_not_called_to_read_inventory_or_detail() {
    use otto_core::memory as port;
    use otto_core::operation::OperationControl;

    struct External;

    #[async_trait::async_trait]
    impl port::MemoryService for External {
        fn describe(&self) -> port::ServiceDescription {
            let mut description = port::ServiceDescription::new("test-external".into());
            description
                .capabilities
                .push(port::Capability::new(port::Operation::Recall));
            description
                .capabilities
                .push(port::Capability::new(port::Operation::Inspect));
            description
        }

        async fn recall(
            &self,
            _: &port::RecallRequest,
            _: &dyn OperationControl,
        ) -> port::Result<port::RecallResult> {
            panic!("the inspector must not ask the external backend to recall")
        }

        async fn inspect(
            &self,
            _: &port::InspectRequest,
            _: &dyn OperationControl,
        ) -> port::Result<port::InspectResult> {
            panic!("the inspector must not query an external backend")
        }
    }

    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let mut builder = crate::fixtures::builder(workspace.path(), sessions.path());
    crate::fixtures::wire_file_memory(&mut builder, workspace.path(), store.path());
    let service = Arc::new(External);
    let shared = builder.shared_mut();
    shared.memory.extension = Some(crate::runtime::wiring::MemoryExtension::new(
        service.clone(),
        port::Scope {
            namespace: "user".into(),
            id: "external-user".into(),
        },
    ));
    shared.memory.client = Some(Arc::new(
        crate::memory::client::Client::new(service).unwrap(),
    ));
    let runtime = crate::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    let controller = Controller::new(builder, true, session, runner, info);

    let page = controller.workspace_memory_page(None).unwrap();
    assert_eq!(page.inventory_state, "unsupported");
    assert!(page.strategy.contains("selection strategy unknown"));
    assert!(page.rows.is_empty() && page.next_cursor.is_none());
    assert_eq!(
        controller
            .workspace_memory_detail("external-note", "1")
            .unwrap(),
        None
    );
}

fn snapshot(
    status: WorkspaceRecallStatus,
    records: Vec<WorkspaceRecallItem>,
) -> WorkspaceRecallSnapshot {
    WorkspaceRecallSnapshot {
        sent_at: 35,
        query: Some(QUERY.into()),
        status,
        records,
        position: None,
    }
}

fn recall_item(
    scope: &Scope,
    revision: Option<&str>,
    sent: Option<bool>,
    updated_notice: Option<bool>,
) -> WorkspaceRecallItem {
    WorkspaceRecallItem {
        id: "note".into(),
        revision: revision.map(str::to_owned),
        scope: RecallScope {
            namespace: scope.namespace.clone(),
            id: scope.id.clone(),
        },
        standing: false,
        sent,
        updated_notice,
    }
}

#[test]
fn comparison_uses_scope_revision_and_independent_evidence() {
    let workspace = Scope::new("workspace", "current");
    let other = Scope::new("workspace", "other");
    let cases = [
        (
            recall_item(&workspace, Some("2"), Some(true), None),
            "Body sent",
        ),
        (
            recall_item(&workspace, Some("2"), Some(false), None),
            "Returned; body not sent",
        ),
        (
            recall_item(&workspace, Some("2"), None, None),
            "Returned; could not verify body was sent",
        ),
        (
            recall_item(&workspace, Some("1"), Some(true), Some(true)),
            "Current revision not compared; rev 1: Body sent; update notice sent",
        ),
        (
            recall_item(&workspace, Some("1"), Some(true), Some(false)),
            "Current revision not compared; rev 1: Body sent",
        ),
        (
            recall_item(&workspace, Some("1"), None, None),
            "Current revision not compared; rev 1: Returned; could not verify body was sent",
        ),
        (
            recall_item(&workspace, None, Some(true), Some(true)),
            NO_COMPARISON,
        ),
        (
            recall_item(&other, Some("2"), Some(true), Some(true)),
            "Current revision was not in the recall results",
        ),
    ];
    for (item, expected) in cases {
        let snapshot = snapshot(WorkspaceRecallStatus::Returned, vec![item]);
        assert_eq!(
            comparison(Some(&snapshot), &workspace, "note", "2"),
            expected
        );
    }
    for status in [WorkspaceRecallStatus::Failed, WorkspaceRecallStatus::NotRun] {
        let snapshot = snapshot(status, vec![]);
        assert_eq!(
            comparison(Some(&snapshot), &workspace, "note", "2"),
            NO_COMPARISON
        );
    }
}

#[test]
fn recent_does_not_claim_counts_or_references_without_evidence() {
    let workspace = Scope::new("workspace", "current");
    let user = Scope::new("user", "user");
    let item = recall_item(&workspace, Some("1"), Some(true), Some(true));
    let mut snapshot = snapshot(WorkspaceRecallStatus::Returned, vec![item]);
    let lifecycle = RecordLifecycle {
        id: "note".into(),
        revision: Some("2".into()),
        status: RecordStatus::Active,
    };
    let project = |snapshot: &WorkspaceRecallSnapshot| {
        recent(
            snapshot,
            &workspace,
            &user,
            true,
            &[(0, &lifecycle)],
            str::to_owned,
        )
    };
    let unverified = project(&snapshot);
    assert!(unverified.summary.contains("could not be verified"));
    assert!(unverified.rows[0].contains("current revision differs"));
    snapshot.records[0].sent = Some(false);
    assert!(
        project(&snapshot)
            .summary
            .contains("verified 0 record bodies sent")
    );
    snapshot.records[0].sent = Some(true);
    snapshot.position = Some(0);
    let verified = project(&snapshot);
    assert_eq!(verified.position, Some(0));
    assert_eq!(verified.sent_at, 35);
    assert!(verified.summary.contains("verified 1 record body sent"));
    assert_eq!(verified.query.as_deref(), Some(QUERY));
    assert!(!format!("{verified:?}").contains(QUERY));
    assert!(verified.rows[0].contains("scope and update time"));
    assert!(!verified.rows[0].contains(QUERY));
    snapshot.records[0].id.clear();
    snapshot.records[0].sent = None;
    let plugin = recent(&snapshot, &workspace, &user, false, &[], str::to_owned);
    assert!(plugin.rows[0].contains("Plugin did not provide a reference"));
    assert!(plugin.rows[0].contains("selection unknown"));
    assert!(plugin.summary.contains("could not be verified"));
    snapshot.status = WorkspaceRecallStatus::Failed;
    let failed = project(&snapshot);
    assert!(failed.summary.contains("recall failed"));
    assert!(failed.position.is_none());
    assert!(failed.rows.is_empty());
}
