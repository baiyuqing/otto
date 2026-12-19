//! Unit tests of the engine's pure functions: `init`, `bound`,
//! `idempotency_key`, `retry_delay` and `decide`.

use super::*;
use crate::spec::{Backoff, RetryStrategy};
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

fn overrides(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

const PARAMS: &str = "spec:
  entrypoint: work
  arguments:
    parameters:
    - { name: env, enum: [dev, prod], value: dev }
    - { name: note, value: none }
  templates:
  - name: work
    tool: { name: bash, arguments: {} }
";

#[test]
fn init_applies_known_overrides_and_rejects_unknown_ones() {
    let b = bundle(PARAMS);
    let state = init("r1", &b, &overrides(&[("note", "hello")]), 7).unwrap();
    assert_eq!(
        state.parameters,
        overrides(&[("env", "dev"), ("note", "hello")])
    );
    assert_eq!(state.started_at_ms, 7);
    assert_eq!(
        init("r1", &b, &overrides(&[("zz", "1")]), 0),
        Err("unknown workflow parameter \"zz\"".to_string())
    );
}

#[test]
fn init_checks_enum_values() {
    let b = bundle(PARAMS);
    let state = init("r1", &b, &overrides(&[("env", "prod")]), 0).unwrap();
    assert_eq!(state.parameters["env"], "prod");
    assert_eq!(
        init("r1", &b, &overrides(&[("env", "qa")]), 0),
        Err("workflow parameter \"env\" must be one of dev, prod".to_string())
    );
}

#[test]
fn init_accepts_a_value_of_exactly_the_rendered_limit() {
    let b = bundle(PARAMS);
    let at_limit = "x".repeat(template::MAX_RENDERED_BYTES);
    let state = init("r1", &b, &overrides(&[("note", &at_limit)]), 0).unwrap();
    assert_eq!(state.parameters["note"].len(), template::MAX_RENDERED_BYTES);
    let over = "x".repeat(template::MAX_RENDERED_BYTES + 1);
    assert_eq!(
        init("r1", &b, &overrides(&[("note", &over)]), 0),
        Err("workflow parameter \"note\" is too large".to_string())
    );
}

#[test]
fn bound_keeps_64_kib_and_cuts_longer_text_with_a_marker() {
    assert_eq!(MAX_RESULT_BYTES, 65_536);
    let exact = "a".repeat(MAX_RESULT_BYTES);
    assert_eq!(bound(&exact), exact);
    let long = "a".repeat(MAX_RESULT_BYTES + 1);
    let cut = bound(&long);
    assert_eq!(cut.len(), MAX_RESULT_BYTES);
    assert_eq!(
        cut,
        format!(
            "{}{TRUNCATED}",
            "a".repeat(MAX_RESULT_BYTES - TRUNCATED.len())
        )
    );
}

#[test]
fn bound_cuts_before_a_character_that_crosses_the_limit() {
    // The cut point is byte 65524; a two-byte `é` starts at byte 65523, so
    // the cut moves back to 65523 and the `é` is dropped.
    let end = MAX_RESULT_BYTES - TRUNCATED.len();
    let text = format!("{}é{}", "a".repeat(end - 1), "b".repeat(100));
    let cut = bound(&text);
    assert_eq!(cut, format!("{}{TRUNCATED}", "a".repeat(end - 1)));
    assert_eq!(cut.len(), MAX_RESULT_BYTES - 1);
}

#[test]
fn idempotency_key_replaces_characters_outside_the_safe_set() {
    assert_eq!(idempotency_key("r1", "main.a_b-c", 3), "wf-r1-main.a_b-c-3");
    assert_eq!(
        idempotency_key("r1", "main.Each_x-9(12)", 1),
        "wf-r1-main.Each_x-9-12--1"
    );
    assert_eq!(idempotency_key("r1", "a b/c", 2), "wf-r1-a-b-c-2");
}

fn strategy(limit: u32, retry_policy: RetryPolicy) -> RetryStrategy {
    RetryStrategy {
        limit,
        retry_policy,
        backoff: None,
    }
}

fn failed() -> Outcome {
    Outcome::Failed {
        message: "f".into(),
    }
}

fn errored(transient: bool) -> Outcome {
    Outcome::Errored {
        message: "e".into(),
        transient,
    }
}

#[test]
fn retry_delay_allows_limit_retries_after_the_first_attempt() {
    let s = strategy(2, RetryPolicy::Always);
    assert_eq!(retry_delay(Some(&s), 1, &failed()), Some(0));
    assert_eq!(retry_delay(Some(&s), 2, &failed()), Some(0));
    assert_eq!(retry_delay(Some(&s), 3, &failed()), None);
    assert_eq!(retry_delay(Some(&s), 4, &failed()), None);
    let none = strategy(0, RetryPolicy::Always);
    assert_eq!(retry_delay(Some(&none), 1, &failed()), None);
    assert_eq!(retry_delay(None, 1, &failed()), None);
}

#[test]
fn retry_delay_follows_the_retry_policy() {
    let interrupted = Outcome::Interrupted {
        message: "lost".into(),
    };
    let succeeded = Outcome::Succeeded { result: "".into() };
    let cases = [
        (RetryPolicy::Always, failed(), Some(0)),
        (RetryPolicy::Always, errored(false), Some(0)),
        (RetryPolicy::Always, errored(true), Some(0)),
        (RetryPolicy::Always, interrupted.clone(), None),
        (RetryPolicy::Always, succeeded.clone(), None),
        (RetryPolicy::OnFailure, failed(), Some(0)),
        (RetryPolicy::OnFailure, errored(true), None),
        (RetryPolicy::OnError, errored(false), Some(0)),
        (RetryPolicy::OnError, errored(true), Some(0)),
        (RetryPolicy::OnError, failed(), None),
        (RetryPolicy::OnError, interrupted, None),
        (RetryPolicy::OnTransientError, errored(true), Some(0)),
        (RetryPolicy::OnTransientError, errored(false), None),
        (RetryPolicy::OnTransientError, failed(), None),
        (RetryPolicy::OnTransientError, succeeded, None),
    ];
    for (policy, outcome, expected) in cases {
        assert_eq!(
            retry_delay(Some(&strategy(3, policy)), 1, &outcome),
            expected,
            "{policy:?} {outcome:?}"
        );
    }
}

#[test]
fn retry_delay_grows_by_the_factor_up_to_the_cap() {
    let s = RetryStrategy {
        limit: 10,
        retry_policy: RetryPolicy::Always,
        backoff: Some(Backoff {
            duration: Some("1s".into()),
            factor: Some(3),
            max_duration: Some("5s".into()),
        }),
    };
    assert_eq!(retry_delay(Some(&s), 1, &failed()), Some(1000));
    assert_eq!(retry_delay(Some(&s), 2, &failed()), Some(3000));
    assert_eq!(retry_delay(Some(&s), 3, &failed()), Some(5000));
}

const TWO_LEAVES: &str = "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: w1, template: work }
      - { name: w2, template: work }
      - { name: w3, template: work }
  - name: work
    tool: { name: bash, arguments: {} }
";

fn interrupted_run(b: &Bundle) -> RunState {
    let mut s = init("r1", b, &BTreeMap::new(), 0).unwrap();
    advance(&mut s, b, 0);
    let lost = Outcome::Interrupted {
        message: "process lost".into(),
    };
    for node in ["main.w1", "main.w2", "main.w3"] {
        assert_eq!(apply(&mut s, b, node, 1, &lost, 1), Applied::Recorded);
    }
    s
}

#[test]
fn decide_skip_sets_an_empty_result_and_fail_and_retry_do_not() {
    let b = bundle(TWO_LEAVES);
    let mut s = interrupted_run(&b);
    assert_eq!(
        decide(&mut s, "main.w1", Decision::Skip),
        Ok(Decided::Applied)
    );
    assert_eq!(
        decide(&mut s, "main.w2", Decision::Fail),
        Ok(Decided::Applied)
    );
    assert_eq!(
        decide(&mut s, "main.w3", Decision::Retry),
        Ok(Decided::Applied)
    );
    let w1 = &s.nodes["main.w1"];
    assert_eq!(
        (w1.phase, w1.result.as_deref(), w1.message.as_str()),
        (NodePhase::Succeeded, Some(""), "skipped by decision")
    );
    let w2 = &s.nodes["main.w2"];
    assert_eq!(
        (w2.phase, w2.result.as_deref(), w2.message.as_str()),
        (NodePhase::Failed, None, "failed by decision")
    );
    let w3 = &s.nodes["main.w3"];
    assert_eq!(
        (w3.phase, w3.result.as_deref(), w3.message.as_str()),
        (NodePhase::Pending, None, "")
    );
}

const GATE: &str = "spec:
  entrypoint: gate
  templates:
  - name: gate
    suspend: { prompt: 'Go?' }
";

#[test]
fn decide_is_refused_while_stopping_and_after_the_run_ended() {
    let b = bundle(GATE);
    let mut s = init("r1", &b, &BTreeMap::new(), 0).unwrap();
    advance(&mut s, &b, 0);
    assert_eq!(s.nodes["main"].phase, NodePhase::Waiting);
    assert!(stop(&mut s));
    assert_eq!(
        decide(&mut s, "main", Decision::Approve),
        Err("run is stopping".to_string())
    );
    assert_eq!(s.nodes["main"].phase, NodePhase::Waiting);

    let mut s = init("r1", &b, &BTreeMap::new(), 0).unwrap();
    advance(&mut s, &b, 0);
    assert_eq!(
        decide(&mut s, "main", Decision::Approve),
        Ok(Decided::Applied)
    );
    advance(&mut s, &b, 1);
    assert_eq!(s.phase, RunPhase::Succeeded);
    assert_eq!(
        decide(&mut s, "main", Decision::Approve),
        Err("run is succeeded".to_string())
    );
}

#[test]
fn waiting_nodes_lists_gates_and_interrupted_nodes() {
    let b = bundle(
        "spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: gate, template: gate }
      - { name: lost, template: work }
      - { name: done, template: work }
  - name: gate
    suspend: { prompt: 'Go?' }
  - name: work
    tool: { name: bash, arguments: {} }
",
    );
    let mut s = init("r1", &b, &BTreeMap::new(), 0).unwrap();
    advance(&mut s, &b, 0);
    let lost = Outcome::Interrupted {
        message: "process lost".into(),
    };
    apply(&mut s, &b, "main.lost", 1, &lost, 1);
    let ids: Vec<&str> = waiting_nodes(&s).iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, vec!["main.gate", "main.lost"]);
}
