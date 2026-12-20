//! Tests of the composition-root helpers defined in `builder.rs`: the build
//! phase trace, the request sizer of scripted runners, the parent-tool slot,
//! the workflow service, the passphrase transcript flag, the environment of a
//! selection change and the output cap.

use super::*;

fn fixture_builder(root: &Path) -> Builder {
    crate::fixtures::builder(root, &root.join("sessions"))
}

fn labels(phases: &[(&'static str, Duration)]) -> Vec<&'static str> {
    phases.iter().map(|(label, _)| *label).collect()
}

#[test]
fn mark_build_trace_appends_each_label_in_call_order_and_skips_a_disabled_trace() {
    let mut trace = Some(BuildTrace::new());
    mark_build_trace(&mut trace, "phase/one");
    mark_build_trace(&mut trace, "phase/two");
    assert_eq!(
        labels(&trace.expect("enabled trace").entries),
        ["phase/one", "phase/two"]
    );

    let mut disabled: Option<BuildTrace> = None;
    mark_build_trace(&mut disabled, "phase/one");
    assert!(disabled.is_none());
}

#[tokio::test]
async fn build_runner_with_trace_returns_the_seven_build_phases_in_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = fixture_builder(dir.path());
    let runtime = crate::fixtures::initial_runtime(&builder);
    let session = SharedSession::memory(crate::fixtures::header("trace-session", dir.path()));

    let (runner, phases) = builder
        .build_runner_with(
            &session,
            &runtime,
            RunnerBuild {
                trace: true,
                ..RunnerBuild::default()
            },
        )
        .await
        .expect("traced runner");
    assert_eq!(
        labels(&phases),
        [
            "runner/setup",
            "runner/catalogs",
            "runner/mcp",
            "runner/provider",
            "runner/workspace-context",
            "runner/subagents",
            "runner/registry-and-options",
        ]
    );
    runner.close();

    let (runner, phases) = builder
        .build_runner_with(&session, &runtime, RunnerBuild::default())
        .await
        .expect("untraced runner");
    assert!(phases.is_empty(), "a build without trace returns no phases");
    runner.close();
    session.close_resources().await;
}

#[test]
fn scripted_sizer_counts_the_bytes_of_the_system_prompt_and_message_text() {
    // "héllo" is 6 bytes: the size counts bytes, not characters.
    let request = Request {
        system_prompt: "abc".to_string(),
        messages: vec![crate::fixtures::user("héllo"), crate::fixtures::user("xy")],
        ..Request::default()
    };
    assert_eq!(
        ScriptedSizer
            .serialized_request_size(&request)
            .expect("size"),
        11
    );

    let prompt_only = Request {
        system_prompt: "system".to_string(),
        ..Request::default()
    };
    assert_eq!(
        ScriptedSizer
            .serialized_request_size(&prompt_only)
            .expect("size"),
        6
    );
}

struct NoParentTools;

impl ParentToolFactory for NoParentTools {
    fn tools(
        &self,
        _context: &ParentToolContext,
    ) -> Result<Vec<Box<dyn Tool + Send + Sync>>, String> {
        Ok(Vec::new())
    }
}

#[test]
fn parent_tool_slot_keeps_the_first_installed_factory() {
    let slot = ParentToolSlot::default();
    assert!(!slot.installed());
    assert!(slot.get().is_none());

    let first: Arc<dyn ParentToolFactory> = Arc::new(NoParentTools);
    let second: Arc<dyn ParentToolFactory> = Arc::new(NoParentTools);
    assert!(slot.install(Arc::clone(&first)), "the first install wins");
    assert!(slot.installed());
    assert!(
        !slot.install(Arc::clone(&second)),
        "a second install is refused"
    );

    let installed = slot.get().expect("installed factory");
    assert!(Arc::ptr_eq(&installed, &first));
    assert!(!Arc::ptr_eq(&installed, &second));
    // Clones share one slot: every workspace builder of a process sees it.
    let shared = slot.clone();
    assert!(shared.installed());
    assert!(Arc::ptr_eq(&shared.get().expect("shared factory"), &first));
}

#[test]
fn workflow_service_binds_the_open_run_store_to_this_workspace() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    assert!(
        builder.workflow_service().is_none(),
        "no run store, no service"
    );

    let store = builder
        .storage
        .workflow(&dir.path().join("workflow-runs.db"))
        .expect("workflow store");
    builder.shared_mut().workflow = Some(Arc::clone(&store));
    let service = builder.workflow_service().expect("service");
    assert!(Arc::ptr_eq(&service.store, &store));
    assert_eq!(service.workspace, builder.workspace_path);
    let prefix = format!("pid{}-", std::process::id());
    assert!(service.owner.starts_with(&prefix), "{}", service.owner);
    // The owner id is fixed for the process.
    assert_eq!(
        builder.workflow_service().expect("service").owner,
        service.owner
    );
}

#[test]
fn use_passphrase_transcripts_sets_the_flag_passphrase_transcripts_reports() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = fixture_builder(dir.path());
    assert!(!builder.passphrase_transcripts());
    builder.use_passphrase_transcripts();
    assert!(builder.passphrase_transcripts());
}

#[test]
fn resume_environment_drops_only_the_runtime_selectors() {
    let environment = HashMap::from([
        ("OTTO_PROVIDER".to_string(), "beta".to_string()),
        ("OTTO_MODEL".to_string(), "beta/gpt-beta".to_string()),
        ("OTTO_UI".to_string(), "repl".to_string()),
        ("ALPHA_KEY".to_string(), "sk-alpha-secret".to_string()),
        ("OTTO_THINKING".to_string(), "high".to_string()),
    ]);
    assert_eq!(
        resume_environment(&environment),
        HashMap::from([
            ("ALPHA_KEY".to_string(), "sk-alpha-secret".to_string()),
            ("OTTO_THINKING".to_string(), "high".to_string()),
        ])
    );
    assert_eq!(resume_environment(&HashMap::new()), HashMap::new());
}

#[test]
fn output_cap_keeps_a_positive_cap_and_clamps_a_negative_one_to_zero() {
    assert_eq!(output_cap(65_536), 65_536);
    assert_eq!(output_cap(1), 1);
    assert_eq!(output_cap(0), 0);
    assert_eq!(output_cap(-1), 0);
    assert_eq!(output_cap(i64::MIN), 0);
}
