//! A sandbox driver that fails to launch the child, driven through the bash
//! tool. The tool lives in `otto-tool`, the driver double in
//! `otto_application::faults::sandbox`.

use std::sync::Arc;
use std::time::Duration;

use otto_application::faults::sandbox::{FaultyDriver, SandboxOp};
use otto_core::model::EffectCertainty;
use otto_faults::{Fault, FaultError, FaultPlan, Rule, Trigger};
use otto_sandbox::workspace::confined::Workspace;
use otto_sandbox::{Executor, FilesystemMode, NetworkMode, Policy};
use otto_tool::Tool;
use otto_tool::bash::BashTool;
use otto_tool::testutil::run;

#[tokio::test]
async fn a_driver_launch_failure_is_not_started_and_runs_nothing() {
    let dir = tempfile::tempdir().expect("a temporary directory is creatable");
    let workspace = Workspace::new(dir.path()).expect("the workspace opens");
    let plan = FaultPlan::new(vec![Rule::new(
        SandboxOp::Execute,
        Trigger::Nth(1),
        Fault::Before(FaultError::Os(libc::EAGAIN)),
    )]);
    let executor = Executor::new(
        Arc::new(FaultyDriver::new(
            Arc::new(otto_sandbox::direct::DirectDriver::new()),
            plan.clone(),
        )),
        Policy {
            filesystem: FilesystemMode::Unconfined,
            network: NetworkMode::Allow,
        },
        workspace.root(),
    )
    .expect("the executor opens");
    let tool = BashTool::new(
        &workspace,
        Arc::new(executor),
        "/bin/sh",
        vec!["PATH=/usr/bin:/bin".to_owned()],
        Duration::from_secs(3),
        4096,
        &[],
    )
    .expect("the configuration is valid");

    let result = run(&tool as &dyn Tool, r#"{"command":"touch marker"}"#).await;

    assert!(result.is_error, "{result:?}");
    assert_eq!(result.content, "sandbox execution unavailable");
    assert_eq!(
        result
            .outcome_override
            .as_ref()
            .expect("the concrete tool classified this boundary")
            .effect_certainty,
        EffectCertainty::NotStarted
    );
    assert!(!workspace.root().join("marker").exists());
    plan.assert_all_fired();
}
