use super::*;
use crate::workflow::{RunStatus, StepStatus};

fn gate(root: &Path) {
    std::fs::write(
        root.join(".otto/workflows/gate-only.toml"),
        "version = 1\ndescription = \"lease gate\"\n[[steps]]\nid = \"gate\"\nkind = \"approval\"\nprompt = \"Accept?\"\n",
    )
    .unwrap();
}

async fn composed(builder: &Builder) -> Arc<crate::workflow::Controller> {
    crate::runtime::workflow::shared_controller(builder, &runtime(), &mut Vec::new())
        .await
        .unwrap()
}

async fn waiting(controller: &crate::workflow::Controller, id: &str) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(request) = controller.requests(id).unwrap().into_iter().next() {
                while controller.active_runs() != 0 {
                    tokio::task::yield_now().await;
                }
                return request.id;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("human gate was not reached")
}

#[tokio::test]
async fn independent_local_builders_release_both_idle_windows_and_reject_stale_effects() {
    let (dir, _) = crate::workflow::conversation_tests::fixture();
    gate(dir.path());
    // Separate Shared, storage connections, approvals and controller cells:
    // only the actual workspace and OS flock are shared.
    let a = builder(dir.path());
    let b = builder(dir.path());
    let session_a = a.create_session(&runtime()).unwrap();
    let runner_a = a.build_runner(&session_a, &runtime()).await.unwrap();
    let ca = a.workflows.get().unwrap().clone();
    let cb = composed(&b).await;
    assert!(!Arc::ptr_eq(&ca, &cb));
    assert!(crate::runtime::workflow::lock_workspace(&a.home, &a.workspace_path).is_ok());

    let first = cb
        .start("gate-only", "B before A uses workflow")
        .await
        .unwrap();
    let request = waiting(&cb, &first.id).await;
    assert_eq!(cb.get(&first.id).unwrap().status, RunStatus::Waiting);
    assert!(crate::runtime::workflow::lock_workspace(&a.home, &a.workspace_path).is_err());
    assert!(ca.start("gate-only", "stale A").await.is_err());
    assert!(ca.cancel(&first.id).await.is_err());
    assert!(ca.respond(&request, false).await.is_err());
    assert_eq!(cb.requests(&first.id).unwrap()[0].status, "pending");
    cb.respond(&request, true).await.unwrap();
    cb.wait(&first.id).await.unwrap();

    let own = ca.start("gate-only", "A owns then finishes").await.unwrap();
    let own_request = waiting(&ca, &own.id).await;
    ca.respond(&own_request, true).await.unwrap();
    assert_eq!(ca.wait(&own.id).await.unwrap().status, RunStatus::Succeeded);

    let later = cb.start("gate-only", "B after A finishes").await.unwrap();
    let later_request = waiting(&cb, &later.id).await;
    assert!(ca.cancel(&later.id).await.is_err());
    assert!(ca.resume(&later.id, None).await.is_err());
    cb.respond(&later_request, true).await.unwrap();
    cb.wait(&later.id).await.unwrap();
    assert!(crate::runtime::workflow::lock_workspace(&a.home, &a.workspace_path).is_ok());
    crate::runtime::workflow::close(&a).await;
    assert!(ca.start("gate-only", "closed controller").await.is_err());
    crate::runtime::workflow::close(&b).await;
    runner_a.close();
    session_a.close_resources().await;
}

#[tokio::test]
async fn independent_builder_can_start_after_owner_finishes_but_stays_alive() {
    let (dir, _) = crate::workflow::conversation_tests::fixture();
    gate(dir.path());
    let a = builder(dir.path());
    let ca = composed(&a).await;
    let own = ca.start("gate-only", "first owner").await.unwrap();
    let request = waiting(&ca, &own.id).await;
    ca.respond(&request, true).await.unwrap();
    assert_eq!(ca.wait(&own.id).await.unwrap().status, RunStatus::Succeeded);
    let b = builder(dir.path());
    let cb = composed(&b).await;
    let later = cb.start("gate-only", "second owner").await.unwrap();
    let request = waiting(&cb, &later.id).await;
    cb.respond(&request, true).await.unwrap();
    cb.wait(&later.id).await.unwrap();
    crate::runtime::workflow::close(&a).await;
    crate::runtime::workflow::close(&b).await;
}

#[tokio::test]
async fn concurrent_independent_builders_admit_only_one_workflow_owner() {
    let (dir, _) = crate::workflow::conversation_tests::fixture();
    gate(dir.path());
    let a = builder(dir.path());
    let b = builder(dir.path());
    let ca = composed(&a).await;
    let cb = composed(&b).await;
    let (first, second) = tokio::join!(ca.start("gate-only", "A"), cb.start("gate-only", "B"));
    assert_ne!(
        first.is_ok(),
        second.is_ok(),
        "exactly one owner must be admitted"
    );
    let (owner, run) = match (first, second) {
        (Ok(run), Err(_)) => (&ca, run),
        (Err(_), Ok(run)) => (&cb, run),
        _ => unreachable!("admission invariant checked"),
    };
    let request = waiting(owner, &run.id).await;
    owner.respond(&request, false).await.unwrap();
    owner.wait(&run.id).await.unwrap();
    crate::runtime::workflow::close(&a).await;
    crate::runtime::workflow::close(&b).await;
}

#[tokio::test]
async fn idle_controller_recovers_crashed_owner_only_after_reacquiring_workspace() {
    use crate::workflow::WorkflowStore;
    let (dir, catalog) = crate::workflow::conversation_tests::fixture();
    gate(dir.path());
    let a = builder(dir.path());
    let ca = composed(&a).await;
    let crashed = crate::runtime::workflow::lock_workspace(&a.home, &a.workspace_path).unwrap();
    let store = crate::workflow::Store::open(&dir.path().join(".otto/workflows.db")).unwrap();
    let definition = catalog.lookup("documentation-review").unwrap();
    store
        .create_run(
            "crashed-owner",
            definition,
            &a.workspace_path,
            "p",
            "provider",
            "m",
            "",
        )
        .unwrap();
    let step = &definition.steps[0].id;
    store
        .claim_ready("crashed-owner", step, "synthetic-attempt.jsonl")
        .unwrap();
    assert!(
        ca.start("gate-only", "blocked before recovery")
            .await
            .is_err()
    );
    assert_eq!(
        store.get_run("crashed-owner").unwrap().unwrap().status,
        RunStatus::Running
    );
    drop(crashed);
    let own = ca.start("gate-only", "recover then admit").await.unwrap();
    let recovered = store.get_run("crashed-owner").unwrap().unwrap();
    assert_eq!(recovered.status, RunStatus::Paused);
    assert_eq!(recovered.steps[0].status, StepStatus::Interrupted);
    let request = waiting(&ca, &own.id).await;
    ca.respond(&request, false).await.unwrap();
    ca.wait(&own.id).await.unwrap();
    crate::runtime::workflow::close(&a).await;
}

#[tokio::test]
async fn explicit_runtime_builder_reserves_workspace_even_while_idle() {
    let (dir, _) = crate::workflow::conversation_tests::fixture();
    let a = Arc::new(builder(dir.path()));
    let controller =
        crate::runtime::workflow::build_controller(a.clone(), &runtime(), &mut Vec::new())
            .await
            .unwrap();
    assert!(crate::runtime::workflow::lock_workspace(&a.home, &a.workspace_path).is_err());
    controller.close().await;
    assert!(crate::runtime::workflow::lock_workspace(&a.home, &a.workspace_path).is_err());
    drop(controller);
    drop(a);
    let b = builder(dir.path());
    assert!(crate::runtime::workflow::lock_workspace(&b.home, &b.workspace_path).is_ok());
}

#[tokio::test]
async fn independent_builder_cannot_recover_or_mutate_an_active_step() {
    use crate::fixtures::subagent_doubles::{FakeProvider, assistant_text, match_any};
    let (dir, _) = crate::workflow::conversation_tests::fixture();
    let a = builder(dir.path());
    let b = builder(dir.path());
    let release = CancellationToken::new();
    let started = CancellationToken::new();
    let provider = FakeProvider::new();
    let hook_release = release.clone();
    let hook_started = started.clone();
    provider.set_hook(Arc::new(move |cancel, _| {
        let release = hook_release.clone();
        let started = hook_started.clone();
        Box::pin(async move {
            started.cancel();
            tokio::select! { () = release.cancelled() => {}, () = cancel.cancelled() => {} }
        })
    }));
    provider.add_route(
        match_any,
        vec![assistant_text("review complete", Usage::default())],
    );
    TEST_PROVIDERS
        .lock()
        .unwrap()
        .push((a.home.clone(), provider));
    TEST_SCRIPTED_SUBAGENT_HOMES
        .lock()
        .unwrap()
        .push(a.home.clone());
    let ca = composed(&a).await;
    let cb = composed(&b).await;
    let run = ca.start("documentation-review", "scope").await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), started.cancelled())
        .await
        .unwrap();
    assert!(cb.start("documentation-review", "contender").await.is_err());
    assert!(cb.cancel(&run.id).await.is_err());
    assert!(cb.resume(&run.id, None).await.is_err());
    assert!(cb.fork(&run.id, "review").await.is_err());
    assert!(
        ca.get(&run.id)
            .unwrap()
            .steps
            .iter()
            .any(|s| s.status == StepStatus::Running)
    );
    release.cancel();
    let request = waiting(&ca, &run.id).await;
    assert!(
        cb.cancel(&run.id).await.is_err(),
        "gate must retain ownership after the step"
    );
    ca.respond(&request, true).await.unwrap();
    ca.wait(&run.id).await.unwrap();
    assert!(crate::runtime::workflow::lock_workspace(&a.home, &a.workspace_path).is_ok());
    crate::runtime::workflow::close(&a).await;
    crate::runtime::workflow::close(&b).await;
    TEST_PROVIDERS
        .lock()
        .unwrap()
        .retain(|(home, _)| home != &a.home);
    TEST_SCRIPTED_SUBAGENT_HOMES
        .lock()
        .unwrap()
        .retain(|home| home != &a.home);
}
