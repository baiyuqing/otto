use super::*;

#[test]
fn tool_outcomes_distinguish_success_retryable_failure_and_unknown_effect() {
    use EffectCertainty::*;
    use OperationDisposition::*;
    assert_eq!(
        tool_outcome("ok", false, Succeeded, Completed),
        Outcome::Succeeded {
            result: "ok".into()
        }
    );
    assert_eq!(
        tool_outcome("bad input", true, Error, NotStarted),
        Outcome::Failed {
            message: "bad input".into()
        }
    );
    assert_eq!(
        tool_outcome("HTTP 503 from upstream", true, Error, KnownNoEffect),
        Outcome::Errored {
            message: "HTTP 503 from upstream".into(),
            transient: true
        }
    );
    assert_eq!(
        tool_outcome("slow", true, DeadlineExceeded, NotStarted),
        Outcome::Errored {
            message: "slow".into(),
            transient: true
        }
    );
    assert!(matches!(
        tool_outcome("lost", true, Interrupted, Unknown),
        Outcome::Interrupted { .. }
    ));
}

fn run_named(phase: otto_workflow::engine::RunPhase, message: &str) -> Run {
    let bundle = otto_workflow::validate::Bundle {
        document: otto_workflow::spec::parse(
            "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: ship }\nspec:\n  entrypoint: gate\n  templates:\n  - name: gate\n    suspend: {}\n",
        )
        .unwrap(),
        refs: Default::default(),
    };
    let mut state = otto_workflow::engine::init("r1", &bundle, &Default::default(), 0).unwrap();
    state.phase = phase;
    state.message = message.into();
    Run {
        id: "r1".into(),
        workspace: "/ws".into(),
        name: "ship".into(),
        revision: 1,
        bundle,
        state,
        idempotency_key: String::new(),
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

#[test]
fn notices_name_the_run_the_step_and_how_to_answer() {
    let run = run_named(otto_workflow::engine::RunPhase::Waiting, "");
    let gate = gate_notice(&run, "main.approve", "Ship it?");
    assert!(gate.contains("ship (r1)"), "{gate}");
    assert!(
        gate.contains("otto workflow decide r1 main.approve approve"),
        "{gate}"
    );
    let done = finished_notice(&run_named(
        otto_workflow::engine::RunPhase::Failed,
        "step x failed",
    ));
    assert_eq!(done, "[workflow] ship (r1) ended: failed - step x failed");
}

#[tokio::test]
async fn a_gate_reaches_the_session_as_a_notice_with_the_bell() {
    use otto_workflow::driver::Notifier;
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = Arc::new(crate::fixtures::controller(workspace.path(), sessions.path()).await);
    let notifier = ControllerNotifier(Arc::downgrade(&controller));
    let run = run_named(otto_workflow::engine::RunPhase::Waiting, "");
    notifier.gate(&run, "main", "Ship it?");
    assert!(controller.take_bell());
    // A client that follows notices by id (serve, ACP) sees the same line.
    let (routed, _) = controller.routed_notices_since(0);
    assert!(routed.iter().any(|n| n.text.contains("waits at step main")));
    let notices = controller.take_notices();
    assert!(
        notices.iter().any(|n| n.contains("waits at step main")),
        "{notices:?}"
    );
    drop(controller);
    notifier.finished(&run); // no controller left: a no-op, never a panic
}
