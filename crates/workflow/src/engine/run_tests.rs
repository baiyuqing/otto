//! Run-level engine tests: `depends` results, omitted children, fan-out
//! from `withParam`, stopping, run messages and variable lookup.

use super::*;
use crate::validate::Bundle;

const HEAD: &str = "apiVersion: otto.dev/v1alpha1\nkind: Workflow\nmetadata: { name: t }\n";

fn unvalidated(spec: &str) -> Bundle {
    Bundle {
        document: crate::spec::parse(&format!("{HEAD}{spec}")).unwrap(),
        refs: Default::default(),
    }
}

fn bundle(spec: &str) -> Bundle {
    let bundle = unvalidated(spec);
    crate::validate::validate(&bundle).unwrap();
    bundle
}

fn run(bundle: &Bundle) -> RunState {
    init("r1", bundle, &BTreeMap::new(), 0).unwrap()
}

fn started(commands: &[Command]) -> Vec<String> {
    commands
        .iter()
        .filter_map(|c| match c {
            Command::Start(a) => Some(a.node.clone()),
            _ => None,
        })
        .collect()
}

fn arguments(commands: &[Command], node: &str) -> serde_json::Value {
    commands
        .iter()
        .find_map(|c| match c {
            Command::Start(Attempt {
                node: n,
                work: Work::Tool { arguments, .. },
                ..
            }) if n == node => Some(arguments.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no start of {node}"))
}

fn ok(text: &str) -> Outcome {
    Outcome::Succeeded {
        result: text.into(),
    }
}

fn failed(message: &str) -> Outcome {
    Outcome::Failed {
        message: message.into(),
    }
}

fn phase_and_message(state: &RunState, id: &str) -> (NodePhase, String) {
    let node = &state.nodes[id];
    (node.phase, node.message.clone())
}

#[test]
fn depends_sees_errored_skipped_and_omitted_results() {
    let b = bundle(
        "spec:
  entrypoint: main
  arguments: { parameters: [{ name: coin, value: heads }] }
  templates:
  - name: main
    dag:
      tasks:
      - { name: e, template: work }
      - { name: s, template: work, when: '{{workflow.parameters.coin}} == tails' }
      - { name: o, template: work, depends: e.Succeeded }
      - { name: after-e, template: work, depends: e.Errored }
      - { name: after-s, template: work, depends: s.Skipped }
      - { name: after-o, template: work, depends: o.Omitted }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    assert_eq!(
        started(&advance(&mut s, &b, 0)),
        vec!["main.e", "main.after-s"]
    );
    assert_eq!(s.nodes["main.s"].phase, NodePhase::Skipped);
    let error = Outcome::Errored {
        message: "400".into(),
        transient: false,
    };
    apply(&mut s, &b, "main.e", 1, &error, 1);
    let next = started(&advance(&mut s, &b, 1));
    assert_eq!(next, vec!["main.after-e", "main.after-o"]);
    assert_eq!(s.nodes["main.o"].phase, NodePhase::Omitted);
    for node in ["main.after-e", "main.after-o", "main.after-s"] {
        if s.nodes[node].phase == NodePhase::Running {
            apply(&mut s, &b, node, 1, &ok(""), 2);
        }
    }
    advance(&mut s, &b, 2);
    assert_eq!(s.phase, RunPhase::Succeeded);
}

#[test]
fn any_succeeded_reads_items_of_an_expansion_and_the_result_of_a_leaf() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: each, template: work, withItems: [a, b], continueOn: { failed: true } }
      - { name: leaf, template: work }
      - { name: after-each, template: work, depends: each.AnySucceeded }
      - { name: after-leaf, template: work, depends: leaf.AnySucceeded }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(&mut s, &b, "main.each(0)", 1, &failed("no"), 1);
    apply(&mut s, &b, "main.each(1)", 1, &ok(""), 1);
    apply(&mut s, &b, "main.leaf", 1, &ok(""), 1);
    let mut next = started(&advance(&mut s, &b, 1));
    next.sort();
    assert_eq!(next, vec!["main.after-each", "main.after-leaf"]);
    assert_eq!(s.nodes["main.each"].phase, NodePhase::Failed);
}

#[test]
fn a_failed_dag_task_fails_the_run_and_omits_tasks_after_it() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: work }
      - { name: b, template: work, depends: a }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(&mut s, &b, "main.a", 1, &failed("boom"), 1);
    assert!(advance(&mut s, &b, 1).is_empty());
    assert_eq!(s.nodes["main"].children, vec!["main.a", "main.b"]);
    assert_eq!(
        phase_and_message(&s, "main.b"),
        (NodePhase::Omitted, "not started after a failure".into())
    );
    assert_eq!(
        phase_and_message(&s, "main"),
        (NodePhase::Failed, "a child step failed".into())
    );
    assert_eq!(s.phase, RunPhase::Failed);
    assert_eq!(s.message, "step main.a failed: boom");
}

#[test]
fn a_failed_step_omits_the_later_groups() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    steps: [[{ name: a, template: work }], [{ name: b, template: work }, { name: c, template: work }]]
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(&mut s, &b, "main.a", 1, &failed("boom"), 1);
    assert!(advance(&mut s, &b, 1).is_empty());
    assert_eq!(s.nodes["main"].children, vec!["main.a", "main.b", "main.c"]);
    for id in ["main.b", "main.c"] {
        assert_eq!(
            phase_and_message(&s, id),
            (NodePhase::Omitted, "not started after a failure".into())
        );
    }
    assert_eq!(s.phase, RunPhase::Failed);
}

#[test]
fn a_dag_whose_dependencies_can_never_be_met_omits_its_tasks() {
    // `validate` rejects this cycle; the engine still ends instead of
    // waiting for ever.
    let b = unvalidated(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: work, depends: b }
      - { name: b, template: work, depends: a }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    assert!(advance(&mut s, &b, 0).is_empty());
    for id in ["main.a", "main.b"] {
        assert_eq!(
            phase_and_message(&s, id),
            (NodePhase::Omitted, "dependencies can never be met".into())
        );
    }
}

const WITH_PARAM: &str = "spec:
  entrypoint: main
  arguments: { parameters: [{ name: list, value: '[\"x\",\"y\"]' }] }
  templates:
  - name: main
    dag:
      tasks:
      - { name: each, template: echo, withParam: '{{workflow.parameters.list}}', arguments: { parameters: [{ name: v, value: '{{item}}' }] } }
  - name: echo
    inputs: { parameters: [{ name: v }] }
    tool: { name: bash, arguments: { command: '{{inputs.parameters.v}}' } }
";

fn with_list(list: &str) -> (Bundle, RunState) {
    let b = bundle(WITH_PARAM);
    let given = BTreeMap::from([("list".to_string(), list.to_string())]);
    let s = init("r1", &b, &given, 0).unwrap();
    (b, s)
}

#[test]
fn with_param_fans_out_over_a_json_list() {
    let (b, mut s) = with_list(r#"["x","y"]"#);
    let commands = advance(&mut s, &b, 0);
    assert_eq!(started(&commands), vec!["main.each(0)", "main.each(1)"]);
    assert_eq!(arguments(&commands, "main.each(0)")["command"], "x");
    assert_eq!(arguments(&commands, "main.each(1)")["command"], "y");
    assert_eq!(s.nodes["main.each"].kind, NodeKind::Expand);
    assert_eq!(
        s.nodes["main.each"].items,
        vec![serde_json::json!("x"), serde_json::json!("y")]
    );
}

#[test]
fn with_param_that_is_not_a_list_fails_the_task() {
    let (b, mut s) = with_list(r#"{"a":1}"#);
    assert!(advance(&mut s, &b, 0).is_empty());
    assert_eq!(
        phase_and_message(&s, "main.each"),
        (
            NodePhase::Failed,
            r#"withParam is not a JSON list: {"a":1}"#.into()
        )
    );
    assert_eq!(s.phase, RunPhase::Failed);
}

#[test]
fn with_param_accepts_max_items_and_refuses_one_more() {
    let max = crate::validate::MAX_ITEMS;
    let list = |n: usize| serde_json::to_string(&(0..n).collect::<Vec<_>>()).unwrap();
    let (b, mut s) = with_list(&list(max));
    assert_eq!(started(&advance(&mut s, &b, 0)).len(), max);
    assert_eq!(s.nodes["main.each"].children.len(), max);

    let (b, mut s) = with_list(&list(max + 1));
    assert!(advance(&mut s, &b, 0).is_empty());
    assert_eq!(
        phase_and_message(&s, "main.each"),
        (NodePhase::Failed, "withParam has too many items".into())
    );
    assert!(s.nodes["main.each"].children.is_empty());
}

#[test]
fn inputs_outside_their_enum_fail_the_node() {
    let b = bundle(
        "spec:
  entrypoint: main
  arguments: { parameters: [{ name: m, value: other }] }
  templates:
  - name: main
    dag:
      tasks:
      - { name: d, template: work }
      - { name: t, template: work, arguments: { parameters: [{ name: mode, value: '{{workflow.parameters.m}}' }] } }
  - name: work
    inputs: { parameters: [{ name: mode, enum: [fast, slow], default: fast }] }
    tool: { name: bash, arguments: { mode: '{{inputs.parameters.mode}}' } }
",
    );
    let mut s = run(&b);
    let commands = advance(&mut s, &b, 0);
    assert_eq!(started(&commands), vec!["main.d"]);
    assert_eq!(arguments(&commands, "main.d")["mode"], "fast");
    assert_eq!(
        phase_and_message(&s, "main.t"),
        (
            NodePhase::Failed,
            "input \"mode\" must be one of fast, slow".into()
        )
    );
}

#[test]
fn a_stopping_run_does_not_retry_or_pause() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: work }
      - { name: b, template: work }
  - name: work
    tool: { name: bash, arguments: {} }
    retryStrategy: { limit: 3, retryPolicy: Always }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    assert!(stop(&mut s));
    apply(&mut s, &b, "main.a", 1, &failed("canceled"), 1);
    let lost = Outcome::Interrupted {
        message: "lost".into(),
    };
    apply(&mut s, &b, "main.b", 1, &lost, 1);
    assert_eq!(s.nodes["main.a"].phase, NodePhase::Failed);
    assert_eq!(s.nodes["main.a"].due_at_ms, None);
    assert_eq!(s.nodes["main.b"].phase, NodePhase::Errored);
    assert!(advance(&mut s, &b, 1).is_empty());
    assert_eq!(s.phase, RunPhase::Stopped);
}

#[test]
fn stopping_omits_unfinished_leaves_at_once_and_keeps_finished_ones() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: x, template: work }
      - { name: y, template: work }
      - { name: gate, template: gate }
  - name: work
    tool: { name: bash, arguments: {} }
  - name: gate
    suspend: { duration: 10s }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    assert_eq!(s.nodes["main.gate"].due_at_ms, Some(10_000));
    apply(&mut s, &b, "main.x", 1, &ok("X"), 1);
    assert!(stop(&mut s));
    assert_eq!(
        advance(&mut s, &b, 2),
        vec![Command::Cancel {
            node: "main.y".into()
        }]
    );
    assert_eq!(
        phase_and_message(&s, "main.x"),
        (NodePhase::Succeeded, "".into())
    );
    assert_eq!(
        phase_and_message(&s, "main.gate"),
        (NodePhase::Omitted, "stopped by request".into())
    );
    assert_eq!(s.nodes["main.gate"].due_at_ms, None);
    assert_eq!(s.nodes["main.y"].phase, NodePhase::Running);
}

#[test]
fn the_run_message_names_the_first_unhandled_failure() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: work, continueOn: { failed: true } }
      - { name: b, template: work }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(&mut s, &b, "main.a", 1, &failed("bad-a"), 1);
    apply(&mut s, &b, "main.b", 1, &failed("bad-b"), 1);
    advance(&mut s, &b, 1);
    assert_eq!(s.phase, RunPhase::Failed);
    assert_eq!(s.message, "step main.b failed: bad-b");

    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(&mut s, &b, "main.a", 1, &failed("bad-a"), 1);
    apply(&mut s, &b, "main.b", 1, &ok(""), 1);
    advance(&mut s, &b, 1);
    assert_eq!(s.phase, RunPhase::Succeeded);
    assert_eq!(s.message, "");
}

#[test]
fn a_run_with_a_gate_and_active_work_is_running_not_waiting() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: gate, template: gate }
      - { name: w, template: work }
  - name: gate
    suspend: { prompt: 'Go?' }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    assert_eq!(s.nodes["main.gate"].phase, NodePhase::Waiting);
    assert_eq!(s.phase, RunPhase::Running);
    apply(&mut s, &b, "main.w", 1, &ok(""), 1);
    advance(&mut s, &b, 1);
    assert_eq!(s.phase, RunPhase::Waiting);
}

#[test]
fn the_retry_limit_counts_retries_after_the_first_attempt() {
    let b = bundle(
        "spec:
  entrypoint: call
  templates:
  - name: call
    tool: { name: bash, arguments: {} }
    retryStrategy: { limit: 2 }
",
    );
    let transient = Outcome::Errored {
        message: "503".into(),
        transient: true,
    };
    let mut s = run(&b);
    for attempt in 1..=2 {
        assert_eq!(started(&advance(&mut s, &b, 0)), vec!["main"]);
        apply(&mut s, &b, "main", attempt, &transient, 0);
        assert_eq!(s.nodes["main"].phase, NodePhase::Retrying, "{attempt}");
    }
    assert_eq!(started(&advance(&mut s, &b, 0)), vec!["main"]);
    apply(&mut s, &b, "main", 3, &transient, 0);
    assert_eq!(s.nodes["main"].phase, NodePhase::Errored);

    let b = bundle(
        "spec:
  entrypoint: call
  templates:
  - name: call
    tool: { name: bash, arguments: {} }
    retryStrategy: { limit: 0 }
",
    );
    let mut s = run(&b);
    advance(&mut s, &b, 0);
    apply(&mut s, &b, "main", 1, &transient, 0);
    assert_eq!(s.nodes["main"].phase, NodePhase::Errored);
}

#[test]
fn variables_expose_the_run_id_attempt_and_sibling_status_and_outputs() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: a, template: produce }
      - { name: b, template: read, depends: a, arguments: { parameters: [{ name: s, value: '{{tasks.a.status}}' }, { name: id, value: '{{tasks.a.outputs.parameters.id}}' }] } }
  - name: produce
    tool: { name: bash, arguments: { uid: '{{workflow.uid}}', attempt: '{{node.attempt}}' } }
    outputs: { parameters: [{ name: id, valueFrom: { jsonPath: '$.id' } }] }
  - name: read
    inputs: { parameters: [{ name: s }, { name: id }] }
    tool: { name: bash, arguments: { status: '{{inputs.parameters.s}}', id: '{{inputs.parameters.id}}' } }
",
    );
    let mut s = run(&b);
    let first = advance(&mut s, &b, 0);
    assert_eq!(
        arguments(&first, "main.a"),
        serde_json::json!({ "uid": "r1", "attempt": "1" })
    );
    apply(&mut s, &b, "main.a", 1, &ok(r#"{"id": 42}"#), 1);
    let second = advance(&mut s, &b, 1);
    assert_eq!(
        arguments(&second, "main.b"),
        serde_json::json!({ "status": "Succeeded", "id": "42" })
    );
}
