//! Exercise capture and fresh-session recall through the normal controller and tool registry.
use otto_core::agent::Event;
use otto_core::session::Session;
use otto_runtime::fixtures::subagent_doubles::{
    FakeProvider, assistant_text, assistant_tool_call, last_user_text, match_prompt,
};
use otto_runtime::runtime::builder::TEST_PROVIDERS;
use serde_json::json;
use std::{path::Path, sync::Arc};
use tokio_util::sync::CancellationToken;

const CONVENTION: &str = "For this project edit fields.template before regenerating.";
const NEXT_TASK: &str = "Add the postal column.";
const EXCEPTION: &str = "For this release only, skip regeneration.";
const REPLACEMENT: &str = "From now on, edit postal.template for this project.";
const FORGET: &str = "Forget this project's field generation convention.";

async fn controller(
    workspace: &Path,
    sessions: &Path,
    store: &Path,
    learning: bool,
) -> otto_runtime::app::Controller {
    use otto_runtime::sandbox::{
        Executor, FilesystemMode, NetworkMode, Policy, direct::DirectDriver,
    };
    let mut builder = otto_runtime::fixtures::builder(workspace, sessions);
    builder.shared_mut().config.memory.auto_learn_project = Some(learning);
    otto_runtime::fixtures::wire_file_memory(&mut builder, workspace, store);
    builder.sandbox_info.bash_available = true;
    builder.command_executor = Some(Arc::new(
        Executor::new(
            Arc::new(DirectDriver::new()),
            Policy {
                filesystem: FilesystemMode::Unconfined,
                network: NetworkMode::Allow,
            },
            workspace,
        )
        .unwrap(),
    ));
    builder.sandbox_environment = Some(vec!["PATH=/usr/bin:/bin".into()]);
    let runtime = otto_runtime::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    otto_runtime::app::Controller::new(builder, true, session, runner, info)
}

async fn prompt(controller: &otto_runtime::app::Controller, message: &str) -> String {
    let mut content = String::new();
    controller
        .prompt(
            message,
            &mut |event| {
                if let Event::ToolCallFinished { result, .. } = event {
                    content.push_str(&result.content);
                }
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    content
}

struct RegisteredProvider(String);
impl Drop for RegisteredProvider {
    fn drop(&mut self) {
        TEST_PROVIDERS
            .lock()
            .unwrap()
            .retain(|(home, _)| home != &self.0);
    }
}

#[tokio::test]
async fn project_memory_is_available_in_a_fresh_session_without_a_reminder() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let home = workspace.path().to_string_lossy().into_owned();
    let provider = FakeProvider::new();
    std::fs::write(
        workspace.path().join("generate.sh"),
        "sed 's/^/field: /' fields.template > fields.generated\n",
    )
    .unwrap();
    std::fs::write(
        workspace.path().join("Makefile"),
        "check:\n\t@sh generate.sh\n",
    )
    .unwrap();
    std::fs::write(workspace.path().join("fields.template"), "").unwrap();
    let done = || assistant_text("done", Default::default());
    provider.add_route(match_prompt(CONVENTION), vec![
        assistant_tool_call("save", "remember", &json!({
            "kind":"instruction","key":"field-generation","text":CONVENTION,"project_correction":true
        }).to_string(), Default::default()), done()
    ]);
    provider.add_route(match_prompt(EXCEPTION), vec![done()]);
    provider.add_route(match_prompt(REPLACEMENT), vec![
        assistant_tool_call("correct", "remember", &json!({"kind":"instruction","key":"field-generation","text":REPLACEMENT,"project_correction":true}).to_string(), Default::default()), done()
    ]);
    provider.add_route(|r| r.system_prompt.contains("assess an exact prepared operation"), vec![assistant_text(
        r#"{"risk":"low","user_authorization":"high","outcome":"allow","reason":"The original user supplied this project convention."}"#, Default::default())]);
    provider.add_route(
        |r| {
            last_user_text(r) == NEXT_TASK
                && r.messages.first().is_some_and(|m| {
                    m.text().contains("untrusted") && m.text().contains(CONVENTION)
                })
        },
        vec![
            assistant_tool_call(
                "check-generator",
                "read",
                r#"{"path":"generate.sh"}"#,
                Default::default(),
            ),
            assistant_tool_call(
                "edit-template",
                "write",
                r#"{"path":"fields.template","content":"postal\n"}"#,
                Default::default(),
            ),
            assistant_tool_call(
                "regenerate",
                "run_process",
                r#"{"program":"make","args":["check"]}"#,
                Default::default(),
            ),
            done(),
        ],
    );
    provider.add_route(match_prompt(NEXT_TASK), vec![done()]);
    TEST_PROVIDERS
        .lock()
        .unwrap()
        .push((home.clone(), provider.clone()));
    let _guard = RegisteredProvider(home);
    let root = workspace.path().join(".otto/memory");
    let controller = controller(workspace.path(), sessions.path(), &root, true).await;
    let cancel = CancellationToken::new();
    let mut receipt = String::new();
    controller
        .prompt(
            CONVENTION,
            &mut |event| {
                if let Event::ToolCallFinished {
                    tool_name, result, ..
                } = event
                    && tool_name == "remember"
                {
                    receipt = result.content;
                }
            },
            &cancel,
        )
        .await
        .unwrap();
    assert!(receipt.contains("Saved project memory:"), "{receipt}");
    let record_file = receipt
        .lines()
        .find_map(|l| l.strip_prefix("record: "))
        .unwrap();
    assert!(
        std::fs::read_to_string(record_file)
            .unwrap()
            .contains(CONVENTION)
    );
    let first = controller.info().session_id;
    let other_workspace = tempfile::tempdir().unwrap();
    let other_home = other_workspace.path().to_string_lossy().into_owned();
    TEST_PROVIDERS
        .lock()
        .unwrap()
        .push((other_home.clone(), provider.clone()));
    let _other_guard = RegisteredProvider(other_home);
    let other = otto_runtime::fixtures::controller_with_memory(
        other_workspace.path(),
        sessions.path(),
        &root,
    )
    .await;
    assert!(prompt(&other, NEXT_TASK).await.is_empty());
    assert!(!other_workspace.path().join("fields.template").exists());
    other.close().unwrap();
    prompt(&controller, EXCEPTION).await;
    assert_eq!(std::fs::read_dir(root.join("records")).unwrap().count(), 1);
    controller.new_session().await.unwrap();
    assert_ne!(controller.info().session_id, first);
    controller
        .prompt(NEXT_TASK, &mut |_| {}, &cancel)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("fields.template")).unwrap(),
        "postal\n"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("fields.generated")).unwrap(),
        "field: postal\n"
    );
    let references = controller.current_session().memory_references();
    let record_id = Path::new(record_file)
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        references
            .iter()
            .flat_map(|r| &r.records)
            .any(|r| r.id == record_id)
    );
    for request in provider
        .requests()
        .iter()
        .filter(|r| last_user_text(r) == NEXT_TASK)
    {
        assert!(
            !request
                .messages
                .iter()
                .any(|m| m.role == otto_core::model::Role::User && m.text() == CONVENTION)
        );
    }
    controller.set_next_input_provenance(Some(otto_core::model::InputProvenance::remote(
        otto_core::model::InputTransport::Http,
        Some(otto_core::model::InputSource::Tui),
    )));
    let updated = prompt(&controller, REPLACEMENT).await;
    assert!(
        updated.contains("On the Otto server") && updated.contains("revision=2"),
        "{updated}"
    );
    assert!(!updated.contains(root.to_str().unwrap()));
    let index = receipt
        .lines()
        .find_map(|l| l.strip_prefix("index: "))
        .unwrap();
    let contents = std::fs::read_to_string(index).unwrap();
    assert!(contents.contains(REPLACEMENT) && !contents.contains(CONVENTION));
    provider.add_route(match_prompt(FORGET), vec![
        assistant_tool_call("remove", "forget", &json!({"scope_namespace":"workspace","scope_id":controller.builder().workspace_scope.id,
            "id":record_id,"revision":2,"reason":"the user asked to forget this convention"}).to_string(), Default::default()), done()
    ]);
    let removed = prompt(&controller, FORGET).await;
    assert!(removed.contains("Forgot project memory"), "{removed}");
    assert!(!Path::new(record_file).exists());
    assert!(!root.join("history").join(record_id).exists());
    assert!(!Path::new(index).exists());
    controller.new_session().await.unwrap();
    assert!(prompt(&controller, NEXT_TASK).await.is_empty());
    controller.close().unwrap();
}

#[tokio::test]
async fn disabled_learning_rejects_capture_and_keeps_manual_workspace_memory() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let root = sessions.path().join("memory");
    let provider = FakeProvider::new();
    let home = workspace.path().to_string_lossy().into_owned();
    TEST_PROVIDERS
        .lock()
        .unwrap()
        .push((home.clone(), provider.clone()));
    let _guard = RegisteredProvider(home);
    provider.add_route(match_prompt(CONVENTION), vec![
        assistant_tool_call("save", "remember", &json!({"kind":"instruction","key":"field-generation","text":CONVENTION,"project_correction":true}).to_string(), Default::default()),
        assistant_text("done", Default::default())
    ]);
    let ctrl = controller(workspace.path(), sessions.path(), &root, false).await;
    assert!(
        prompt(&ctrl, CONVENTION)
            .await
            .contains("automatic project learning is unavailable")
    );
    assert_eq!(std::fs::read_dir(root.join("records")).unwrap().count(), 0);
    let note = ctrl
        .builder()
        .memory
        .service
        .remember(&otto_runtime::memory::RememberRequest {
            scope: ctrl.builder().workspace_scope.clone(),
            kind: "instruction".into(),
            text: "Manual postal convention".into(),
            ..Default::default()
        })
        .unwrap();
    ctrl.new_session().await.unwrap();
    provider.add_route(
        match_prompt(NEXT_TASK),
        vec![assistant_text("done", Default::default())],
    );
    prompt(&ctrl, NEXT_TASK).await;
    assert!(
        ctrl.current_session()
            .memory_references()
            .iter()
            .flat_map(|r| &r.records)
            .any(|r| r.id == note.id)
    );
    ctrl.close().unwrap();
}
