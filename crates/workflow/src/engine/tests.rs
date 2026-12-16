use super::*;
use crate::validate::Bundle;

const HEAD: &str = "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: t }\n";

fn bundle(spec: &str) -> Bundle {
    let bundle = Bundle {
        document: crate::spec::parse(&format!("{HEAD}{spec}")).unwrap(),
        refs: Default::default(),
    };
    crate::validate::validate(&bundle).unwrap();
    bundle
}

fn run(bundle: &Bundle) -> RunState {
    init("r1", bundle, &BTreeMap::new(), 0).unwrap()
}

fn started(commands: &[Command]) -> Vec<Attempt> {
    commands
        .iter()
        .filter_map(|c| match c {
            Command::Start(a) => Some(a.clone()),
            _ => None,
        })
        .collect()
}

fn ok(text: &str) -> Outcome {
    Outcome::Succeeded {
        result: text.into(),
    }
}

#[test]
fn a_dag_runs_in_dependency_order_and_passes_results() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: echo, arguments: { parameters: [{ name: x, value: one }] } }
      - { name: b, template: echo, depends: a, arguments: { parameters: [{ name: x, value: '{{tasks.a.outputs.result}}!' }] } }
  - name: echo
    inputs: { parameters: [{ name: x }] }
    tool: { name: bash, arguments: { command: 'echo {{inputs.parameters.x}}', key: '{{node.idempotencyKey}}' } }
",
    );
    let mut s = run(&b);
    let first = started(&advance(&mut s, &b, 0));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].node, "main.a");
    assert_eq!(first[0].idempotency_key, "wf-r1-main.a-1");
    let Work::Tool { arguments, .. } = &first[0].work else {
        panic!()
    };
    assert_eq!(arguments["command"], "echo one");
    assert_eq!(arguments["key"], "wf-r1-main.a-1");
    assert_eq!(
        apply(&mut s, &b, "main.a", 1, &ok("A"), 1),
        Applied::Recorded
    );
    assert_eq!(apply(&mut s, &b, "main.a", 1, &ok("A"), 1), Applied::Stale);
    let second = started(&advance(&mut s, &b, 1));
    let Work::Tool { arguments, .. } = &second[0].work else {
        panic!()
    };
    assert_eq!(arguments["command"], "echo A!");
    apply(&mut s, &b, "main.b", 1, &ok("B"), 2);
    assert!(advance(&mut s, &b, 2).is_empty());
    assert_eq!(s.phase, RunPhase::Succeeded);
}

#[test]
fn steps_groups_run_in_order_and_when_skips() {
    let b = bundle(
        "spec:
  entrypoint: main
  arguments: { parameters: [{ name: coin, value: heads }] }
  templates:
  - name: main
    steps:
    - - { name: s1, template: echo }
      - { name: s2, template: echo }
    - - { name: heads, template: echo, when: '{{workflow.parameters.coin}} == heads' }
      - { name: tails, template: echo, when: '{{workflow.parameters.coin}} == tails' }
  - name: echo
    tool: { name: bash, arguments: { command: 'true' } }
",
    );
    let mut s = run(&b);
    let first = started(&advance(&mut s, &b, 0));
    assert_eq!(first.len(), 2);
    for a in &first {
        apply(&mut s, &b, &a.node, 1, &ok(""), 1);
    }
    let second = started(&advance(&mut s, &b, 1));
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].node, "main.heads");
    assert_eq!(s.nodes["main.tails"].phase, NodePhase::Skipped);
    apply(&mut s, &b, "main.heads", 1, &ok(""), 2);
    advance(&mut s, &b, 2);
    assert_eq!(s.phase, RunPhase::Succeeded);
}

#[test]
fn with_items_fans_out_and_collects_results() {
    let b = bundle(
        "spec:
  entrypoint: main
  parallelism: 2
  templates:
  - name: main
    dag:
      tasks:
      - { name: each, template: echo, withItems: [a, b, c], arguments: { parameters: [{ name: x, value: '{{item}}' }] } }
      - { name: sum, template: echo, depends: each, arguments: { parameters: [{ name: x, value: '{{tasks.each.outputs.result}}' }] } }
  - name: echo
    inputs: { parameters: [{ name: x }] }
    tool: { name: bash, arguments: { command: '{{inputs.parameters.x}}' } }
",
    );
    let mut s = run(&b);
    let first = started(&advance(&mut s, &b, 0));
    assert_eq!(first.len(), 2, "parallelism caps leaves");
    for a in &first {
        apply(&mut s, &b, &a.node, 1, &ok(&format!("\"{}\"", a.node)), 1);
    }
    let rest = started(&advance(&mut s, &b, 1));
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].node, "main.each(2)");
    apply(&mut s, &b, "main.each(2)", 1, &ok("3"), 2);
    let sum = started(&advance(&mut s, &b, 2));
    let Work::Tool { arguments, .. } = &sum[0].work else {
        panic!()
    };
    assert_eq!(arguments["command"], r#"["main.each(0)","main.each(1)",3]"#);
}

#[test]
fn transient_errors_retry_with_backoff_and_new_keys() {
    let b = bundle(
        "spec:
  entrypoint: call
  templates:
  - name: call
    tool: { name: mcp__api__post, arguments: {} }
    retryStrategy: { limit: 2, backoff: { duration: 1s, factor: 2 } }
",
    );
    let mut s = run(&b);
    let a1 = started(&advance(&mut s, &b, 0));
    let transient = Outcome::Errored {
        message: "503".into(),
        transient: true,
    };
    apply(&mut s, &b, "main", 1, &transient, 0);
    assert_eq!(s.nodes["main"].phase, NodePhase::Retrying);
    assert!(
        started(&advance(&mut s, &b, 999)).is_empty(),
        "backoff not due"
    );
    let a2 = started(&advance(&mut s, &b, 1000));
    assert_ne!(a1[0].idempotency_key, a2[0].idempotency_key);
    apply(&mut s, &b, "main", 2, &transient, 1000);
    assert!(
        started(&advance(&mut s, &b, 2999)).is_empty(),
        "second backoff is 2 s"
    );
    started(&advance(&mut s, &b, 3000));
    apply(&mut s, &b, "main", 3, &transient, 3000);
    advance(&mut s, &b, 3000);
    assert_eq!(s.nodes["main"].phase, NodePhase::Errored);
    assert_eq!(s.phase, RunPhase::Failed);

    // A permanent error is not retried under the default policy.
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(
        &mut s,
        &b,
        "main",
        1,
        &Outcome::Errored {
            message: "400".into(),
            transient: false,
        },
        0,
    );
    advance(&mut s, &b, 0);
    assert_eq!(s.phase, RunPhase::Failed);
}

#[test]
fn suspend_waits_for_a_decision_and_repeats_are_no_ops() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    steps:
    - - { name: gate, template: gate }
    - - { name: after, template: work }
  - name: gate
    suspend: { prompt: 'Ship {{workflow.name}}?' }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    let commands = advance(&mut s, &b, 0);
    assert_eq!(
        commands,
        vec![Command::Gate {
            node: "main.gate".into(),
            prompt: "Ship t?".into()
        }]
    );
    assert_eq!(s.phase, RunPhase::Waiting);
    assert!(
        advance(&mut s, &b, 1).is_empty(),
        "the gate is published once"
    );
    assert_eq!(
        decide(&mut s, "main.gate", Decision::Approve),
        Ok(Decided::Applied)
    );
    assert_eq!(
        decide(&mut s, "main.gate", Decision::Approve),
        Ok(Decided::AlreadyApplied)
    );
    assert!(
        decide(&mut s, "main.gate", Decision::Reject).is_err(),
        "a conflicting answer"
    );
    assert_eq!(started(&advance(&mut s, &b, 2)).len(), 1);
}

#[test]
fn a_timed_suspend_resumes_on_its_own() {
    let b = bundle(
        "spec:
  entrypoint: wait
  templates:
  - name: wait
    suspend: { duration: 10s }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    advance(&mut s, &b, 9_999);
    assert_eq!(s.phase, RunPhase::Waiting);
    advance(&mut s, &b, 10_000);
    assert_eq!(s.phase, RunPhase::Succeeded);
}

#[test]
fn an_interrupted_attempt_pauses_the_run_for_a_decision() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: write, template: work }
      - { name: other, template: work }
  - name: work
    tool: { name: bash, arguments: {} }
    retryStrategy: { limit: 5, retryPolicy: Always }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    let lost = Outcome::Interrupted {
        message: "process lost".into(),
    };
    apply(&mut s, &b, "main.write", 1, &lost, 1);
    advance(&mut s, &b, 1);
    assert_eq!(
        s.nodes["main.write"].phase,
        NodePhase::Interrupted,
        "never auto-retried"
    );
    apply(&mut s, &b, "main.other", 1, &ok(""), 2);
    assert!(started(&advance(&mut s, &b, 2)).is_empty());
    assert_eq!(s.phase, RunPhase::Paused);
    decide(&mut s, "main.write", Decision::Retry).unwrap();
    let again = started(&advance(&mut s, &b, 3));
    assert_eq!(again[0].attempt, 2);
    assert_eq!(again[0].idempotency_key, "wf-r1-main.write-2");
    apply(&mut s, &b, "main.write", 2, &ok(""), 4);
    advance(&mut s, &b, 4);
    assert_eq!(s.phase, RunPhase::Succeeded);
}

#[test]
fn stop_cancels_running_work_then_ends_and_is_idempotent() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    steps: [[{ name: a, template: work }], [{ name: b, template: work }]]
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    assert!(stop(&mut s));
    assert!(!stop(&mut s));
    assert_eq!(
        advance(&mut s, &b, 1),
        vec![Command::Cancel {
            node: "main.a".into()
        }]
    );
    assert_eq!(s.phase, RunPhase::Stopping);
    apply(
        &mut s,
        &b,
        "main.a",
        1,
        &Outcome::Errored {
            message: "canceled".into(),
            transient: true,
        },
        2,
    );
    assert!(advance(&mut s, &b, 2).is_empty());
    assert_eq!(s.phase, RunPhase::Stopped);
    assert_eq!(
        s.nodes["main.a"].phase,
        NodePhase::Errored,
        "no retry while stopping"
    );
}

#[test]
fn the_deadline_fails_the_run_and_on_exit_sees_the_status() {
    let b = bundle(
        "spec:
  entrypoint: work
  activeDeadlineSeconds: 5
  templates:
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    assert_eq!(
        advance(&mut s, &b, 5_000),
        vec![Command::Cancel {
            node: "main".into()
        }]
    );
    apply(
        &mut s,
        &b,
        "main",
        1,
        &Outcome::Errored {
            message: "canceled".into(),
            transient: true,
        },
        5_001,
    );
    advance(&mut s, &b, 5_001);
    assert_eq!(s.phase, RunPhase::Failed);

    let b = bundle(
        "spec:
  entrypoint: work
  onExit: notify
  templates:
  - name: work
    tool: { name: bash, arguments: {} }
  - name: notify
    tool: { name: bash, arguments: { status: '{{workflow.status}}' } }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(
        &mut s,
        &b,
        "main",
        1,
        &Outcome::Failed {
            message: "boom".into(),
        },
        1,
    );
    let exit = started(&advance(&mut s, &b, 1));
    let Work::Tool { arguments, .. } = &exit[0].work else {
        panic!()
    };
    assert_eq!(arguments["status"], "Failed");
    apply(&mut s, &b, "onExit", 1, &ok(""), 2);
    advance(&mut s, &b, 2);
    assert_eq!(s.phase, RunPhase::Failed, "the entrypoint failed");
}

#[test]
fn depends_on_failure_handles_it_and_outputs_are_extracted() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: risky, template: work }
      - { name: cleanup, template: work, depends: risky.Failed }
      - { name: next, template: work, depends: risky.Succeeded }
  - name: work
    tool: { name: bash, arguments: {} }
    outputs: { parameters: [{ name: id, valueFrom: { jsonPath: '$.id' } }] }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(
        &mut s,
        &b,
        "main.risky",
        1,
        &Outcome::Failed {
            message: "no".into(),
        },
        1,
    );
    let cleanup = started(&advance(&mut s, &b, 1));
    assert_eq!(cleanup[0].node, "main.cleanup");
    assert_eq!(s.nodes["main.next"].phase, NodePhase::Omitted);
    apply(&mut s, &b, "main.cleanup", 1, &ok(r#"{"id": 7}"#), 2);
    assert_eq!(s.nodes["main.cleanup"].outputs["id"], "7");
    advance(&mut s, &b, 2);
    assert_eq!(
        s.phase,
        RunPhase::Succeeded,
        "the handled failure does not fail the run"
    );
}
