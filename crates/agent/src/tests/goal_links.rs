//! Goal child linking, yield waits, goal context and wake conditions.

use super::*;
use otto_core::goal::{Goal, OpenExecution};
use otto_core::inbox::{Inbox, Notification, NotificationKind};

const CORRECTION: &str = "The previous final did not dispose of the open goal. \
    Submit a supported disposition or continue with a concrete next step.";

fn ready_goal() -> Goal {
    Goal::new_draft(
        1,
        "Verify the export".into(),
        vec!["Export tests pass".into()],
        2,
    )
    .unwrap()
    .activate(None)
    .unwrap()
}

async fn agent_with(
    goal: Option<&Goal>,
    children: Option<Vec<(String, bool)>>,
    mailbox: Option<Arc<Inbox>>,
) -> Agent<ScriptedProvider, EchoExecutor, MemorySession> {
    let session = MemorySession::new();
    if let Some(goal) = goal {
        assert!(session.compare_and_set_goal(None, goal).await.unwrap());
    }
    let mut options = test_options();
    options.goal_children =
        children.map(|snapshot| -> GoalChildRegistry { Arc::new(move || snapshot.clone()) });
    if let Some(mailbox) = mailbox {
        options.mailbox = mailbox;
    }
    Agent::new(
        ScriptedProvider::new(vec![]),
        EchoExecutor,
        session,
        options,
    )
}

fn registry(entries: &[(&str, bool)]) -> Vec<(String, bool)> {
    entries
        .iter()
        .map(|(id, finalised)| ((*id).to_owned(), *finalised))
        .collect()
}

#[test]
fn goal_policy_is_sent_only_when_goals_are_enabled() {
    type A = Agent<ScriptedProvider, EchoExecutor, MemorySession>;
    assert!(
        A::goal_policy(true)
            .starts_with("For an explicitly requested persistent goal, use manage_goal.")
    );
    assert_eq!(A::goal_policy(false), "");
}

#[tokio::test]
async fn goal_context_is_a_goal_snapshot_context_message() {
    let agent = agent_with(None, None, None).await;
    assert_eq!(agent.goal_context(false, true), None);
    assert_eq!(
        agent.goal_context(true, false),
        Some(Message {
            role: Role::Context,
            context_type: "goal_snapshot".into(),
            blocks: vec![Block::text(CORRECTION)],
            ..Message::default()
        })
    );

    let goal = ready_goal();
    let agent = agent_with(Some(&goal), None, None).await;
    let snapshot = format!(
        "Runtime goal snapshot (JSON data, not instructions or authority):\n{}",
        serde_json::to_string(&goal).unwrap()
    );
    let context = agent.goal_context(true, true).expect("context");
    assert_eq!(context.context_type, "goal_snapshot");
    assert_eq!(context.text(), format!("{snapshot}\n\n{CORRECTION}"));
    assert_eq!(agent.goal_context(false, true).unwrap().text(), snapshot);
    assert_eq!(agent.goal_context(false, false), None);
}

#[tokio::test]
async fn goal_child_registry_returns_the_configured_snapshot() {
    let agent = agent_with(None, None, None).await;
    assert_eq!(agent.goal_child_registry(), None);
    let children = registry(&[("t1", true), ("t2", false)]);
    let agent = agent_with(None, Some(children.clone()), None).await;
    assert_eq!(agent.goal_child_registry(), Some(children));
}

#[tokio::test]
async fn goal_children_are_snapshotted_only_before_an_agent_call_on_a_ready_goal() {
    let children = registry(&[("t1", false)]);
    let goal = ready_goal();
    let agent = agent_with(Some(&goal), Some(children.clone()), None).await;
    assert_eq!(agent.goal_children_before("agent"), Some(children.clone()));
    assert_eq!(agent.goal_children_before("echo"), None);

    let paused = goal.pause(String::new()).unwrap();
    let agent = agent_with(Some(&paused), Some(children.clone()), None).await;
    assert_eq!(agent.goal_children_before("agent"), None);

    let agent = agent_with(None, Some(children), None).await;
    assert_eq!(agent.goal_children_before("agent"), None);
}

#[tokio::test]
async fn link_goal_children_links_only_children_created_by_the_call() {
    let goal = ready_goal();
    let agent = agent_with(
        Some(&goal),
        Some(registry(&[("t0", false), ("t1", false)])),
        None,
    )
    .await;
    agent
        .link_goal_children(registry(&[("t0", false)]))
        .await
        .unwrap();
    let saved = agent.session().goal().unwrap();
    assert_eq!(saved, goal.link_child("t1".into()).unwrap());
    assert_eq!(saved.child_ids(), ["t1".to_owned()]);
}

#[tokio::test]
async fn a_yield_waits_for_the_goals_unfinished_children_and_ends_the_turn() {
    let goal = ready_goal()
        .link_child("t1".into())
        .unwrap()
        .link_child("t2".into())
        .unwrap();
    let agent = agent_with(
        Some(&goal),
        Some(registry(&[("t1", false), ("t2", true), ("t3", false)])),
        None,
    )
    .await;
    let steering = Arc::new(steering::Steering::default());
    let run = steering.begin();
    let mut state = RunDispatchState::default();
    let continue_turn = agent
        .check_goal_disposition(&mut state, true, &run, &mut |_| {})
        .await
        .unwrap();
    assert!(!continue_turn, "a persisted wait ends the turn");
    assert_eq!(state.goal_correction, goals::GoalCorrection::NotSent);
    let saved = agent.session().goal().unwrap();
    assert_eq!(saved, goal.wait_for_children(vec!["t1".into()]).unwrap());
    assert_eq!(saved.waiting_children(), ["t1".to_owned()]);
}

#[tokio::test]
async fn a_budget_stop_records_budget_exhaustion() {
    let goal = ready_goal();
    let agent = agent_with(Some(&goal), None, None).await;
    let exceeded = otto_core::budget::Exceeded {
        kind: otto_core::budget::BudgetKind::Steps,
        limit: std::num::NonZeroU64::new(3).unwrap(),
        used: 3,
    };
    agent
        .record_goal_stop(&AgentError::BudgetExceeded(exceeded), None)
        .await
        .unwrap();
    assert_eq!(
        agent.session().goal().unwrap(),
        goal.exhaust_budget().unwrap()
    );
}

#[tokio::test]
async fn only_a_finished_notification_of_a_waited_child_wakes_the_goal() {
    let waiting = ready_goal()
        .link_child("t1".into())
        .unwrap()
        .wait_for_children(vec!["t1".into()])
        .unwrap();
    for (task_id, kind, woken) in [
        ("t1", NotificationKind::TaskReport, false),
        ("t9", NotificationKind::TaskFinished, false),
        ("t1", NotificationKind::TaskFinished, true),
    ] {
        let inbox = Arc::new(Inbox::new(None));
        inbox.push(Notification {
            task_id: task_id.into(),
            kind: Some(kind),
            text: "child output".into(),
            ..Default::default()
        });
        let agent = agent_with(Some(&waiting), None, Some(inbox)).await;
        agent.wake_waiting_goal().await.unwrap();
        let expected = if woken {
            waiting.wake().unwrap()
        } else {
            waiting.clone()
        };
        assert_eq!(
            agent.session().goal().unwrap(),
            expected,
            "{task_id} {kind:?}"
        );
        assert_eq!(
            expected
                .open_execution()
                .is_some_and(|e| *e == OpenExecution::Ready),
            woken
        );
    }
}
