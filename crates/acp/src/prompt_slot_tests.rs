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

fn pending<T>(task: &tokio::task::JoinHandle<T>) -> bool {
    !task.is_finished()
}

#[tokio::test]
async fn a_command_waits_for_the_running_prompt_and_takes_the_slot_after_end() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    slot.begin(&parent).unwrap();
    let waiter = slot.enqueue_command(&parent).unwrap();
    let task = tokio::spawn(waiter.acquire());
    tokio::task::yield_now().await;
    assert!(pending(&task), "the slot is busy");

    slot.end();
    let token = task.await.unwrap().expect("the command runs");
    assert!(!token.is_cancelled());
    assert!(slot.begin(&parent).is_none(), "the command owns the slot");
    slot.end();
    assert!(slot.begin(&parent).is_some());
}

#[tokio::test]
async fn waiting_commands_take_the_slot_in_arrival_order() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    slot.begin(&parent).unwrap();
    let first = slot.enqueue_command(&parent).unwrap();
    let second = slot.enqueue_command(&parent).unwrap();
    // The later command's task starts first.
    let second_task = tokio::spawn(second.acquire());
    let first_task = tokio::spawn(first.acquire());
    tokio::task::yield_now().await;

    slot.end();
    first_task.await.unwrap().expect("first runs");
    tokio::task::yield_now().await;
    assert!(pending(&second_task), "second waits for first to end");
    slot.end();
    second_task.await.unwrap().expect("second runs");
}

#[tokio::test]
async fn cancel_cancels_and_removes_waiting_commands() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    let prompt = slot.begin(&parent).unwrap();
    let task = tokio::spawn(slot.enqueue_command(&parent).unwrap().acquire());
    tokio::task::yield_now().await;

    slot.cancel();
    assert!(prompt.is_cancelled());
    assert!(task.await.unwrap().is_none(), "the command is cancelled");
    assert!(slot.state.lock().unwrap().waiting_commands.is_empty());
    slot.end();
    assert!(slot.begin(&parent).is_some());
}

#[test]
fn an_ordinary_prompt_does_not_overtake_a_waiting_command() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    slot.begin(&parent).unwrap();
    let waiter = slot.enqueue_command(&parent).unwrap();
    slot.end();
    assert!(
        slot.begin(&parent).is_none(),
        "the slot is idle but a command is first"
    );
    drop(waiter);
    assert!(slot.begin(&parent).is_some());
}

#[tokio::test]
async fn a_command_waits_for_open_followup_handles() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    let (followup, _token) = slot.begin_followup(&parent).unwrap();
    let task = tokio::spawn(slot.enqueue_command(&parent).unwrap().acquire());
    tokio::task::yield_now().await;
    assert!(pending(&task));

    slot.end_followup(followup);
    task.await.unwrap().expect("the command runs");
}

#[test]
fn the_seventeenth_waiting_command_is_refused() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    slot.begin(&parent).unwrap();
    let waiters: Vec<_> = (0..ACP_QUEUE_LIMIT)
        .map(|_| slot.enqueue_command(&parent).unwrap())
        .collect();
    assert_eq!(
        slot.enqueue_command(&parent).err(),
        Some("too many commands are waiting (16)")
    );
    drop(waiters);
    assert!(slot.enqueue_command(&parent).is_ok());
}

#[tokio::test]
async fn dropping_a_middle_command_keeps_the_remaining_commands_in_order() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    let first = slot.enqueue_command(&parent).unwrap();
    let abandoned = slot.enqueue_command(&parent).unwrap();
    let last = slot.enqueue_command(&parent).unwrap();
    drop(abandoned);

    let deadline = std::time::Duration::from_secs(2);
    assert!(
        tokio::time::timeout(deadline, first.acquire())
            .await
            .unwrap()
            .is_some()
    );
    assert!(slot.begin(&parent).is_none());
    slot.end();
    assert!(
        tokio::time::timeout(deadline, last.acquire())
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn dropping_the_head_wakes_a_waiter_on_an_idle_slot() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    let head = slot.enqueue_command(&parent).unwrap();
    let mut next = Box::pin(slot.enqueue_command(&parent).unwrap().acquire());
    let (registered, waiting) = tokio::sync::oneshot::channel();
    let mut registered = Some(registered);
    let task = tokio::spawn(std::future::poll_fn(move |cx| {
        let poll = next.as_mut().poll(cx);
        if let Some(registered) = registered.take() {
            assert!(poll.is_pending(), "the head still owns the queue position");
            registered.send(()).unwrap();
        }
        poll
    }));
    let deadline = std::time::Duration::from_secs(2);
    tokio::time::timeout(deadline, waiting)
        .await
        .unwrap()
        .unwrap();
    drop(head);
    // Wait for the task, not the acquire future: polling acquire here would
    // let it observe the new head even if the queue forgot to wake it.
    assert!(
        tokio::time::timeout(deadline, task)
            .await
            .unwrap()
            .unwrap()
            .is_some()
    );
    slot.end();
}

#[tokio::test]
async fn a_dropped_waiter_future_removes_its_entry_and_the_next_waiter_proceeds() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    slot.begin(&parent).unwrap();
    let first = tokio::spawn(slot.enqueue_command(&parent).unwrap().acquire());
    let second = tokio::spawn(slot.enqueue_command(&parent).unwrap().acquire());
    tokio::task::yield_now().await;

    first.abort();
    let _ = first.await;
    assert_eq!(slot.state.lock().unwrap().waiting_commands.len(), 1);
    slot.end();
    second.await.unwrap().expect("the second waiter proceeds");
}
