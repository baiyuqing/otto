//! `TurnBudget::steps_used`: the step count of one controller turn while it is
//! active and after its step limit was reached.

use super::*;

fn turn(tokens: u64, steps: u64) -> TurnBudget {
    let policy = BudgetPolicy {
        max_tokens: Limit::from_count(tokens),
        max_steps: Limit::from_count(steps),
        max_duration: Limit::Unlimited,
    };
    RootBudget::new("root-1", policy, untimed()).new_turn()
}

fn usage(input: i64) -> Option<Usage> {
    Some(Usage {
        input_tokens: input,
        ..Usage::default()
    })
}

#[test]
fn each_admitted_provider_call_counts_one_step() {
    let turn = turn(0, 0);
    assert_eq!(turn.steps_used(), 0);
    for expected in 1..=5 {
        assert_eq!(turn.admit_step(), Ok(()));
        assert_eq!(turn.steps_used(), expected);
    }
    // A shared-limit check (a compaction request) is not a step.
    assert_eq!(turn.admit_shared(), Ok(()));
    assert_eq!(turn.steps_used(), 5);
    // An approval continuation uses a clone and continues the same count.
    let continuation = turn.clone();
    assert_eq!(continuation.admit_step(), Ok(()));
    assert_eq!(continuation.steps_used(), 6);
    assert_eq!(turn.steps_used(), 6);
}

#[test]
fn a_call_refused_by_a_shared_limit_counts_no_step() {
    let turn = turn(10, 0);
    assert_eq!(turn.admit_step(), Ok(()));
    turn.charge(usage(10));
    assert_eq!(turn.admit_step().unwrap_err().kind, BudgetKind::Tokens);
    assert_eq!(turn.steps_used(), 1);
}

#[test]
fn an_exhausted_turn_reports_the_count_at_which_the_limit_was_reached() {
    let turn = turn(0, 2);
    assert_eq!(turn.admit_step(), Ok(()));
    assert_eq!(turn.admit_step(), Ok(()));
    assert_eq!(turn.steps_used(), 2);
    let exceeded = turn.admit_step().unwrap_err();
    assert_eq!(
        exceeded,
        Exceeded {
            kind: BudgetKind::Steps,
            limit: NonZeroU64::new(2).unwrap(),
            used: 2,
        }
    );
    assert_eq!(turn.steps_used(), 2);
    // Later refusals report the same amount and add nothing.
    assert_eq!(turn.admit_step(), Err(exceeded));
    assert_eq!(turn.admit_shared(), Err(exceeded));
    assert_eq!(turn.steps_used(), 2);
}
