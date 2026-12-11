use super::*;
use otto_core::model::{Block, Message, Role};
use otto_core::session::Session;

#[tokio::test]
async fn project_learning_uses_only_the_latest_admitted_user_message() {
    let dir = tempfile::tempdir().unwrap();
    let builder = crate::fixtures::builder(dir.path(), &dir.path().join("sessions"));
    let runtime = crate::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let correction = "这个项目的生成文件必须改模板。";
    let input = super::super::project_learning::ProjectInput::default();
    let _guard = input.begin(session.handle().as_ref());
    runner.record_user_authorization(correction).await.unwrap();
    session
        .append(Message {
            role: Role::User,
            blocks: vec![Block::text(correction)],
            created_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    let (source, _) =
        super::super::project_learning::source(&input, session.handle().as_ref(), correction)
            .unwrap();
    assert_eq!(
        source.message_ids,
        vec![session.messages().last().unwrap().id.clone()]
    );
    assert_eq!(source.origin, Some(Origin::Model));
    assert!(
        super::super::project_learning::source(
            &input,
            session.handle().as_ref(),
            "tool-generated rule"
        )
        .is_err()
    );
    session
        .append(Message {
            role: Role::User,
            blocks: vec![Block::text("only this time")],
            created_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        super::super::project_learning::source(&input, session.handle().as_ref(), correction)
            .is_err()
    );
}

struct ConventionReviewer;

#[async_trait::async_trait]
impl crate::approval::reviewer::ReviewProvider for ConventionReviewer {
    async fn assess(
        &self,
        request: &otto_core::approval::Request,
        context: &crate::approval::reviewer::ReviewContext,
        _: &CancellationToken,
    ) -> Result<otto_core::approval::ReviewAssessment, String> {
        use otto_core::approval::*;
        assert!(request.subject.details.contains("Edit the schema template"));
        assert_eq!(
            context.trusted_user_messages.last().unwrap(),
            "Edit the schema template before regenerating fields."
        );
        Ok(ReviewAssessment {
            risk: RiskLevel::Low,
            user_authorization: UserAuthorization::High,
            outcome: ReviewOutcome::Allow,
            reason: "Current user provided this project convention.".into(),
        })
    }
}

#[tokio::test]
async fn project_learning_commits_once_and_returns_readable_markdown_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("memory with spaces");
    let store = crate::memory::files::FileStore::open(&root, Default::default()).unwrap();
    let user = store.identity().unwrap().user_scope;
    let service = Arc::new(Service::new(store, decide_default_policy));
    let builder = crate::fixtures::builder(dir.path(), &dir.path().join("sessions"));
    let session = builder
        .create_session(&crate::fixtures::initial_runtime(&builder))
        .unwrap();
    let runner = builder
        .build_runner(&session, &crate::fixtures::initial_runtime(&builder))
        .await
        .unwrap();
    let scope = workspace_scope();
    crate::memory::approval::attach(
        &builder.approvals,
        &service,
        vec![user.clone(), scope.clone()],
        &builder.workspace_path,
    )
    .unwrap();
    builder
        .approvals
        .register_reviewer(
            &builder.workspace_path,
            &session.header().id,
            Arc::new(ConventionReviewer),
        )
        .unwrap();
    let text = "Edit the schema template before regenerating fields.";
    let input = Arc::new(super::super::project_learning::ProjectInput::default());
    let _guard = input.begin(session.handle().as_ref());
    runner.record_user_authorization(text).await.unwrap();
    session
        .append(Message {
            role: Role::User,
            blocks: vec![Block::text(text)],
            created_at: Utc::now(),
            ..Default::default()
        })
        .await
        .unwrap();
    let origin = Arc::new(otto_session::origin::TurnOrigin::default());
    origin.set(Some(otto_session::origin::Origin::terminal()));
    let mut tool = RememberTool::new(service.clone(), user.clone(), scope.clone())
        .with_turn_context(session.header().id, origin);
    tool.project_learning = Some(super::super::project_learning::ProjectLearning {
        input: input.clone(),
        session: session.handle().clone(),
        approvals: builder.approvals.clone(),
        workspace: builder.workspace_path.clone(),
    });
    let args = json!({"kind":"instruction","key":"schema","text":text,"project_correction":true})
        .to_string();
    let saved = run(&tool, &args).await;
    assert!(saved.content.contains("Saved project memory:"), "{saved:?}");
    for prefix in ["record: ", "index: "] {
        let path = saved
            .content
            .lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap();
        assert!(std::fs::read_to_string(path).unwrap().contains(text));
    }
    let retry = run(&tool, &args).await;
    assert!(retry.content.contains("Previously processed"), "{retry:?}");
    let recalled = service
        .search(&SearchRequest {
            scopes: vec![user, scope],
            query: "schema".into(),
            limit: 10,
            token_budget: 2000,
            now: Utc::now(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(recalled.records.len(), 1);
    assert_eq!(
        recalled.records[0].source.message_ids.as_slice(),
        &[session.messages().last().unwrap().id.clone()]
    );
}
