//! Session execution authority is the session's scheduler, separate from
//! retained turn replay evidence.

use super::*;
use crate::turn_runner::ServeHost;
use otto_controller::turn_scheduler::{Claim, ClaimKind, ClaimRequest, RunningKind, ScheduleError};

fn activity_turn(id: &str) -> Arc<Turn> {
    let turn = Arc::new(Turn::new(
        id.to_string(),
        turn::TRIGGER_USER,
        CancellationToken::new(),
    ));
    turn.start_running(0);
    turn
}

fn claim_for(
    session: &OpenSession,
    kind: ClaimKind,
    turn: Option<&Arc<Turn>>,
) -> Result<Claim<ServeHost>, ScheduleError<Arc<Turn>>> {
    session.scheduler().claim(ClaimRequest {
        kind,
        key: None,
        input_id: None,
        handle: turn.cloned(),
    })
}

fn is_busy<T>(result: &Result<T, ScheduleError<Arc<Turn>>>) -> bool {
    matches!(result, Err(ScheduleError::Busy))
}

#[tokio::test]
async fn a_turn_holds_activity_until_its_claim_ends_even_after_cancellation() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let first = activity_turn("first");
    let claim = claim_for(&session, ClaimKind::Turn, Some(&first)).expect("idle session");
    first.cancel();
    assert!(first.cancel_token().is_cancelled());
    assert!(is_busy(&claim_for(&session, ClaimKind::Turn, None)));
    assert!(is_busy(&claim_for(&session, ClaimKind::Compaction, None)));

    // A completed replay record alone does not release execution authority.
    first.finish(turn::TurnOutcome::Ok);
    assert!(session.is_working());
    assert!(is_busy(&claim_for(&session, ClaimKind::Compaction, None)));
    drop(claim);
    assert!(!session.is_working());
    let compaction = claim_for(&session, ClaimKind::Compaction, None).expect("released");
    assert_eq!(
        session
            .scheduler_snapshot()
            .expect("scheduler")
            .running
            .map(|running| running.kind),
        Some(RunningKind::Compaction)
    );
    assert!(is_busy(&claim_for(&session, ClaimKind::Turn, None)));
    drop(compaction);
}

#[tokio::test]
async fn a_released_claim_cannot_end_the_claim_that_follows_it() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let first = claim_for(&session, ClaimKind::Compaction, None).expect("idle");
    drop(first);
    let second = claim_for(&session, ClaimKind::Compaction, None).expect("released");
    assert!(
        session.is_working(),
        "the second compaction holds the session"
    );
    assert!(!second.cancel_token().is_cancelled());
    assert!(is_busy(&claim_for(&session, ClaimKind::Turn, None)));
    drop(second);
    assert!(!session.is_working());
}

#[tokio::test]
async fn closing_during_a_turn_never_reopens_admission() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let turn = activity_turn("active");
    let claim = claim_for(&session, ClaimKind::Turn, Some(&turn)).expect("idle");
    session.cancel_work();
    assert!(session.lock().is_closing());
    assert!(
        claim.cancel_token().is_cancelled(),
        "closing cancels the running turn"
    );
    assert!(session.is_working(), "closing retains active ownership");
    assert!(matches!(
        claim_for(&session, ClaimKind::Turn, None),
        Err(ScheduleError::Closed)
    ));
    turn.finish(turn::TurnOutcome::Canceled);
    drop(claim);
    assert!(session.lock().is_closing());
    assert!(matches!(
        claim_for(&session, ClaimKind::Turn, None),
        Err(ScheduleError::Closed)
    ));
    assert!(matches!(
        claim_for(&session, ClaimKind::Compaction, None),
        Err(ScheduleError::Closed)
    ));
}

#[tokio::test]
async fn closing_during_compaction_never_reopens_admission() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let claim = claim_for(&session, ClaimKind::Compaction, None).expect("idle");
    session.cancel_work();
    assert!(session.lock().is_closing());
    assert!(
        claim.cancel_token().is_cancelled(),
        "closing cancels the compaction"
    );
    assert!(session.is_working(), "closing retains active ownership");
    assert!(matches!(
        claim_for(&session, ClaimKind::Turn, None),
        Err(ScheduleError::Closed)
    ));
    drop(claim);
    assert!(session.lock().is_closing());
    assert!(matches!(
        claim_for(&session, ClaimKind::Compaction, None),
        Err(ScheduleError::Closed)
    ));
}

#[tokio::test]
async fn compaction_cannot_overtake_a_queued_turn() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let running = claim_for(&session, ClaimKind::Turn, None).expect("idle");
    let queued = post_turn(&harness, &id, "queued", true).await;
    assert_eq!(queued.status(), StatusCode::OK);
    drop(running);
    assert!(is_busy(&claim_for(&session, ClaimKind::Compaction, None)));
    // The queued turn, not a compaction, takes the session when the claim ends.
    assert_eq!(ends_of(SseReader::new(queued)).await.2, turn::TURN_OK);
}

#[tokio::test]
async fn close_cancels_active_work_and_seals_a_stale_session_handle() {
    let (gate, options) = gated();
    let harness = Harness::with(options);
    let id = harness.create().await;
    let response = post_turn(&harness, &id, "active", false).await;
    assert_eq!(response.status(), StatusCode::OK);
    tokio::time::timeout(Duration::from_secs(5), harness.provider.wait_started(1))
        .await
        .expect("active provider call");
    let session = harness.server.lookup(&id).expect("session");
    let turn = session.current_turn().expect("active turn");
    let closed = harness
        .send("DELETE", &format!("/v1/sessions/{id}"), None)
        .await;
    assert_eq!(closed.status, StatusCode::NO_CONTENT, "{}", closed.body);
    assert!(turn.cancel_token().is_cancelled());
    assert!(session.lock().is_closing());
    assert!(harness.server.lookup(&id).is_none());
    ends_of(SseReader::new(response)).await;
    assert!(
        session.lock().is_closing(),
        "settlement must not reopen a stale handle"
    );
    for queue in [false, true] {
        assert!(
            harness
                .server
                .start_turn(
                    &session,
                    "stale".to_string(),
                    None,
                    (None, None),
                    queue,
                    "",
                    None,
                )
                .is_err()
        );
    }
    assert!(matches!(
        claim_for(&session, ClaimKind::Compaction, None),
        Err(ScheduleError::Closed | ScheduleError::Busy)
    ));
    assert_eq!(harness.provider.texts(), ["active"]);
    gate.cancel();
}

#[tokio::test]
async fn compaction_retains_completed_status_and_replay_while_blocking_new_activity() {
    const TURNS: usize = 3;
    let summary_text = otto_compaction::summary_validate::REQUIRED_SUMMARY_HEADINGS
        .iter()
        .map(|heading| format!("{heading}\nNone.\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let gate = CancellationToken::new();
    let harness = Harness::with(HarnessOptions {
        script: Script {
            deltas: vec![summary_text],
            gate: Some(gate.clone()),
            gate_after_calls: TURNS,
            ..Script::default()
        },
        ..HarnessOptions::default()
    });
    let id = harness.create().await;
    for _ in 0..TURNS {
        super::sessions_cases::complete_turn(&harness, &id, &"x".repeat(80_000)).await;
    }
    let session = harness.server.lookup(&id).expect("session");
    let completed = session.current_turn().expect("completed turn");
    let path = format!("/v1/sessions/{id}/compact");
    let mut compaction = Box::pin(harness.send("POST", &path, None));
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            reply = &mut compaction => panic!("compaction passed gate: {}", reply.body),
            () = harness.provider.wait_started(TURNS + 1) => {}
        }
    })
    .await
    .expect("compaction provider started");
    assert_eq!(
        session
            .scheduler_snapshot()
            .and_then(|snapshot| snapshot.running)
            .map(|running| running.kind),
        Some(RunningKind::Compaction)
    );
    let summary = harness
        .send(
            "GET",
            &format!("/v1/sessions/{id}/turns/{}", completed.id),
            None,
        )
        .await;
    assert_eq!(summary.status, StatusCode::OK);
    assert_eq!(summary.json()["status"], turn::TURN_OK);
    assert!(Arc::ptr_eq(
        &session.current_turn().expect("retained"),
        &completed
    ));
    let mut status = SseReader::new(harness.raw("GET", "/v1/status", None, &[]).await);
    assert_eq!(
        status_snapshot(&mut status).await["sessions"][0]["turn"],
        turn::TURN_OK
    );
    let replay = harness
        .raw(
            "GET",
            &format!("/v1/sessions/{id}/turns/{}/events", completed.id),
            None,
            &[],
        )
        .await;
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(ends_of(SseReader::new(replay)).await.2, turn::TURN_OK);
    assert_eq!(
        post_turn(&harness, &id, "blocked", false).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        harness.send("POST", &path, None).await.status,
        StatusCode::CONFLICT
    );
    let retained_replay = harness
        .raw(
            "GET",
            &format!("/v1/sessions/{id}/turns/{}/events", completed.id),
            None,
            &[],
        )
        .await;
    assert_eq!(retained_replay.status(), StatusCode::OK);
    let queued = post_turn(&harness, &id, "queued-behind-compaction", true).await;
    assert_eq!(queued.status(), StatusCode::OK);
    assert_eq!(
        harness.provider.texts().len(),
        TURNS + 1,
        "queued turn cannot enter the provider yet"
    );
    gate.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), compaction)
        .await
        .expect("compaction ends");
    assert_eq!(result.status, StatusCode::OK, "{}", result.body);
    assert_eq!(ends_of(SseReader::new(queued)).await.2, turn::TURN_OK);
    assert_eq!(
        harness.provider.texts().last().map(String::as_str),
        Some("queued-behind-compaction")
    );
    let next = post_turn(&harness, &id, "next", false).await;
    assert_eq!(next.status(), StatusCode::OK);
    assert_eq!(
        ends_of(SseReader::new(retained_replay)).await.2,
        turn::TURN_OK
    );
    assert_eq!(ends_of(SseReader::new(next)).await.2, turn::TURN_OK);
    assert_eq!(completed.summary().status, turn::TURN_OK);
    assert_eq!(
        completed.read_events(0).await.state,
        turn::StreamState::Finished,
        "retained readers stay completed after a new turn"
    );
}

#[tokio::test]
async fn cancel_work_keeps_compaction_owned_and_seals_its_stale_handle() {
    let harness = Harness::new();
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let claim = claim_for(&session, ClaimKind::Compaction, None).expect("idle");
    session.cancel_work();
    assert!(
        claim.cancel_token().is_cancelled(),
        "close signals compaction cancellation"
    );
    assert!(
        session.is_working(),
        "cancellation retains ownership until settlement"
    );
    assert!(session.lock().is_closing());
    drop(claim);
    assert!(
        session.lock().is_closing(),
        "compaction settlement must preserve Closing"
    );
    assert!(matches!(
        claim_for(&session, ClaimKind::Compaction, None),
        Err(ScheduleError::Closed)
    ));
    assert!(
        harness
            .server
            .start_turn(
                &session,
                "stale".to_string(),
                None,
                (None, None),
                false,
                "",
                None,
            )
            .is_err()
    );
    assert!(harness.provider.texts().is_empty());
}
