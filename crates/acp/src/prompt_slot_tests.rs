use super::*;

#[test]
fn prompt_owner_excludes_other_prompts_and_resets_on_end() {
    let slot = PromptSlot::default();
    let parent = CancellationToken::new();
    let prompt = slot.begin(&parent).unwrap();
    assert!(slot.begin(&parent).is_none());
    assert!(!prompt.is_cancelled());
    slot.cancel();
    assert!(prompt.is_cancelled(), "cancellation targets the prompt");

    slot.end();
    let next = slot.begin(&parent).unwrap();
    assert!(!next.is_cancelled(), "a new owner gets a fresh token");
}

#[test]
fn repeated_prompt_cancellation_retains_ownership_until_end() {
    let slot = PromptSlot::default();
    let parent = CancellationToken::new();
    let prompt = slot.begin(&parent).unwrap();
    slot.cancel();
    slot.cancel();
    assert!(prompt.is_cancelled());
    assert!(slot.begin(&parent).is_none());
    slot.end();
    assert!(!slot.begin(&parent).unwrap().is_cancelled());
}

#[test]
fn canceled_followup_handles_block_new_owners_until_each_handle_ends() {
    let slot = PromptSlot::default();
    let parent = CancellationToken::new();
    let (first, first_token) = slot.begin_followup(&parent).unwrap();
    let (second, second_token) = slot.begin_followup(&parent).unwrap();
    slot.cancel();
    slot.cancel();
    assert!(first_token.is_cancelled());
    assert!(second_token.is_cancelled());
    assert!(slot.begin(&parent).is_none());
    slot.end_followup(first);
    assert!(
        slot.begin(&parent).is_none(),
        "the second canceled handle remains owned"
    );
    slot.end_followup(second);
    assert!(slot.begin(&parent).is_some());
}

#[test]
fn followup_handles_are_limited_and_a_running_prompt_takes_one_slot_of_the_limit() {
    let slot = PromptSlot::default();
    let parent = CancellationToken::new();
    for _ in 0..=ACP_QUEUE_LIMIT {
        slot.begin_followup(&parent).unwrap();
    }
    assert!(
        slot.begin_followup(&parent).is_err(),
        "an idle session holds one running follow-up and sixteen queued"
    );

    let busy = PromptSlot::default();
    busy.begin(&parent).unwrap();
    for _ in 0..ACP_QUEUE_LIMIT {
        busy.begin_followup(&parent).unwrap();
    }
    assert!(busy.begin_followup(&parent).is_err());
}
