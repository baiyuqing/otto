//! Turn scheduling on the server: restored turns, wake retries, compaction
//! and journal outcomes. The scheduler's own rules are tested in
//! `otto-controller`; these tests check what `otto serve` shows for them.

use std::sync::atomic::AtomicU8;

use otto_controller::turn_queue::QueuedPrompt;
use otto_controller::turn_scheduler::{ClaimKind, ClaimRequest};
use otto_core::mailbox::{InMemoryMailbox, PersistError};

use super::*;

const PERSIST_OK: u8 = 0;
const PERSIST_FAILS: u8 = 1;
const PERSIST_UNKNOWN: u8 = 2;

/// A turn queue journal for every session of a harness, and the switch that
/// makes its next writes fail.
fn journal_with() -> (Arc<InMemoryMailbox>, Arc<AtomicU8>) {
    let mode = Arc::new(AtomicU8::new(PERSIST_OK));
    let journal = Arc::new(InMemoryMailbox::new(None));
    let switch = Arc::clone(&mode);
    journal.set_persist(Box::new(move |_| match switch.load(Ordering::SeqCst) {
        PERSIST_OK => Ok(()),
        PERSIST_FAILS => Err(PersistError::before("disk full")),
        _ => Err(PersistError::unknown("directory sync")),
    }));
    (journal, mode)
}

/// Saves `prompts` in the harness's journal and restarts the server, as if
/// the process had stopped with those turns queued. The next session the
/// harness opens restores them.
async fn stop_with_saved(harness: &mut Harness, prompts: &[QueuedPrompt]) {
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let queue = session.ctrl.turn_queue().expect("journal");
    for prompt in prompts {
        queue.save(prompt).expect("saved before the restart");
    }
    harness.restart().await;
}

/// A prompt saved by an earlier process. `turn_id` is 32 hex digits.
fn saved(input_id: &str, turn_id: &str, text: &str) -> QueuedPrompt {
    QueuedPrompt {
        input_id: input_id.to_string(),
        turn_id: turn_id.to_string(),
        text: text.to_string(),
        channel: None,
        origin: None,
        image_dropped: false,
        input_provenance: None,
    }
}

fn restored_turn_id(index: usize) -> String {
    format!("{index:032x}")
}

fn compaction_claim() -> ClaimRequest<Arc<Turn>> {
    ClaimRequest {
        kind: ClaimKind::Compaction,
        key: None,
        input_id: None,
        handle: None,
    }
}

/// Waits until the provider has received `calls` requests.
async fn wait_for_calls(harness: &Harness, calls: usize) {
    for _ in 0..2000 {
        if harness.provider.roles().len() >= calls {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("the provider did not receive {calls} requests");
}

/// D8: the scheduler checks for notifications after a compaction ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_notification_during_a_compaction_is_handled_when_the_compaction_ends() {
    let (harness, tasks) = wake_harness(Script {
        deltas: vec!["ok".to_string()],
        ..Script::default()
    });
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let compaction = session
        .scheduler()
        .claim(compaction_claim())
        .expect("an idle session admits a compaction");

    tasks.notifications().push(notification());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        harness.provider.roles().is_empty(),
        "no wake turn runs during the compaction"
    );

    drop(compaction);
    tokio::time::timeout(Duration::from_secs(2), harness.provider.wait_started(1))
        .await
        .expect("the notification was not handled when the compaction ended");
    assert_eq!(harness.provider.roles(), vec![Role::Context]);
    let turn = session.current_turn().expect("wake turn");
    assert_eq!(turn.trigger, turn::TRIGGER_TASK);
}

/// D6: restored turns do not wait for the next wake check when the wake
/// fails before it starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restored_turns_run_when_the_wake_turn_fails() {
    let (journal, _mode) = journal_with();
    let tasks = Arc::new(otto_subagent::tasks::Tasks::new());
    let mut harness = Harness::with(HarnessOptions {
        script: Script {
            deltas: vec!["ok".to_string()],
            ..Script::default()
        },
        tasks: Some(Arc::clone(&tasks)),
        queue_journal: Some(journal),
        ..HarnessOptions::default()
    });
    stop_with_saved(
        &mut harness,
        &[saved("req-1", &restored_turn_id(1), "restored text")],
    )
    .await;
    tasks.notifications().push(notification());
    harness.server.wake_id_failures.store(1, Ordering::SeqCst);
    let id = harness.create().await;

    let done = harness.wait_turn_done(&id, &restored_turn_id(1)).await;
    assert_eq!(done["status"], turn::TURN_OK, "{done}");
    assert_eq!(
        harness.provider.texts()[0],
        "restored text",
        "the restored turn ran before any wake turn"
    );
}

/// D5: a wake that fails before it starts is retried after 5 s on the
/// scheduler's timer. The clock is paused, so no test waits in real time.
#[tokio::test(start_paused = true)]
async fn a_failed_wake_is_retried_after_five_seconds() {
    let (harness, tasks) = wake_harness(Script {
        deltas: vec!["ok".to_string()],
        ..Script::default()
    });
    harness.server.wake_id_failures.store(1, Ordering::SeqCst);
    let id = harness.create().await;
    tasks.notifications().push(notification());
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        wait_log_lines(&harness, "wake_turn_error").await.len(),
        1,
        "the first wake failed"
    );
    assert!(
        log_lines(&harness, "turn_error").is_empty(),
        "no turn existed to log"
    );

    tokio::time::advance(Duration::from_secs(4)).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert!(harness.provider.roles().is_empty(), "no retry before 5 s");

    tokio::time::advance(Duration::from_secs(2)).await;
    wait_for_calls(&harness, 1).await;
    assert_eq!(harness.provider.roles(), vec![Role::Context]);
    let session = harness.server.lookup(&id).expect("session");
    let turn = session.current_turn().expect("retried wake turn");
    harness.wait_turn_done(&id, &turn.id).await;
    assert_eq!(turn.summary().status, turn::TURN_OK);
}

/// A wake turn that fails inside the turn is logged once, as `turn_error`
/// with the turn id. `wake_turn_error` is for a failure before any turn exists.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_turn_that_fails_inside_the_turn_is_logged_once() {
    let (harness, tasks) = wake_harness(Script {
        error: Some("provider unavailable".to_string()),
        ..Script::default()
    });
    let id = harness.create().await;
    tasks.notifications().push(notification());
    wait_for_calls(&harness, 1).await;
    let session = harness.server.lookup(&id).expect("session");
    let turn = session.current_turn().expect("wake turn");
    let done = harness.wait_turn_done(&id, &turn.id).await;
    assert_eq!(done["status"], turn::TURN_ERROR, "{done}");

    let turn_errors = wait_log_lines(&harness, "turn_error").await;
    assert_eq!(turn_errors.len(), 1, "{}", harness.logged());
    assert!(turn_errors[0].contains(&turn.id), "{}", turn_errors[0]);
    // The scheduler reports the failure to the host right after the turn
    // ends, well inside this wait. The retry comes 5 s later.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        log_lines(&harness, "wake_turn_error").is_empty(),
        "{}",
        harness.logged()
    );
}

/// D9: a wake turn that cannot resume the interrupted turn any more is
/// labelled `task`, although the session still has an interrupted turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_turn_after_the_last_resume_is_labelled_task() {
    let (harness, tasks) = wake_harness(Script {
        deltas: vec!["ok".to_string()],
        ..Script::default()
    });
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let runner = session.ctrl.current_runner().expect("runner");
    otto_transcript::Session::append_custom(
        runner.session(),
        otto_transcript::TURN_CUSTOM_TYPE,
        &otto_transcript::encode_turn_record(&otto_transcript::TurnRecord::started(
            "op_lost",
            otto_transcript::TurnTrigger::User,
            99,
            None,
        )),
    )
    .await
    .expect("seed an interrupted turn whose resumes are used up");
    assert!(session.ctrl.resumes_interrupted_turn());

    tasks.notifications().push(notification());
    tokio::time::timeout(Duration::from_secs(2), harness.provider.wait_started(1))
        .await
        .expect("the notification did not start a wake turn");
    let reply = harness
        .send("GET", &format!("/v1/sessions/{id}"), None)
        .await;
    assert_eq!(
        reply.json()["turn"]["trigger"],
        turn::TRIGGER_TASK,
        "{}",
        reply.body
    );
}

/// D3: a save whose outcome is unknown answers 503 and the turn stays
/// queued and runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_unknown_save_leaves_the_turn_queued_and_it_runs() {
    let (journal, mode) = journal_with();
    let (gate, mut options) = gated();
    options.queue_journal = Some(journal);
    let harness = Harness::with(options);
    let id = harness.create().await;
    let first = post_turn(&harness, &id, "one", false).await;
    harness.provider.wait_started(1).await;

    let path = format!("/v1/sessions/{id}/turns");
    let body = r#"{"text":"two","queue":true,"input_id":"req-2","stream":false}"#;
    mode.store(PERSIST_UNKNOWN, Ordering::SeqCst);
    let unknown = harness.send("POST", &path, Some(body)).await;
    assert_eq!(unknown.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unknown.json()["error"]["code"], "input_commit_unknown");
    mode.store(PERSIST_OK, Ordering::SeqCst);

    // The turn waits in memory: the status counts it and a retry with the
    // same input id returns it.
    let mut status = SseReader::new(harness.raw("GET", "/v1/status", None, &[]).await);
    assert_eq!(
        status_snapshot(&mut status).await["sessions"][0]["queued"],
        1
    );
    let retry = harness
        .raw(
            "POST",
            &path,
            Some(r#"{"text":"two","queue":true,"input_id":"req-2"}"#),
            &[],
        )
        .await;
    assert_eq!(retry.status(), StatusCode::OK);
    let queued_id = turn_header(&retry);

    gate.cancel();
    assert_eq!(ends_of(SseReader::new(first)).await.2, "ok");
    let done = harness.wait_turn_done(&id, &queued_id).await;
    assert_eq!(done["status"], turn::TURN_OK, "{done}");
    assert_eq!(harness.provider.texts(), ["one", "two"]);
    let session = harness.server.lookup(&id).expect("session");
    assert!(
        session
            .ctrl
            .turn_queue()
            .expect("journal")
            .pending()
            .is_empty(),
        "the run removed the saved copy"
    );
}

/// A save that definitely failed queues nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_save_answers_503_and_queues_nothing() {
    let (journal, mode) = journal_with();
    let (gate, mut options) = gated();
    options.queue_journal = Some(journal);
    let harness = Harness::with(options);
    let id = harness.create().await;
    let _first = post_turn(&harness, &id, "one", false).await;
    harness.provider.wait_started(1).await;

    mode.store(PERSIST_FAILS, Ordering::SeqCst);
    let failed = harness
        .send(
            "POST",
            &format!("/v1/sessions/{id}/turns"),
            Some(r#"{"text":"two","queue":true,"stream":false}"#),
        )
        .await;
    assert_eq!(failed.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed.json()["error"]["code"], "input_not_persisted");
    let mut status = SseReader::new(harness.raw("GET", "/v1/status", None, &[]).await);
    assert_eq!(
        status_snapshot(&mut status).await["sessions"][0]["queued"],
        0
    );
    gate.cancel();
}

/// A `DELETE /v1/sessions/{id}` whose journal clear fails changes nothing: the
/// running turn is not cancelled and finishes, the queued turn stays queued
/// and runs after it, and the session stays open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_session_delete_leaves_the_running_and_queued_turns_alone() {
    let (journal, mode) = journal_with();
    let (gate, mut options) = gated();
    options.queue_journal = Some(journal);
    let harness = Harness::with(options);
    let id = harness.create().await;
    let first = post_turn(&harness, &id, "one", false).await;
    harness.provider.wait_started(1).await;
    let queued = post_turn(&harness, &id, "two", true).await;
    assert_eq!(queued.status(), StatusCode::OK);
    let queued_id = turn_header(&queued);

    mode.store(PERSIST_FAILS, Ordering::SeqCst);
    let failed = harness
        .send("DELETE", &format!("/v1/sessions/{id}"), None)
        .await;
    assert_eq!(failed.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed.json()["error"]["code"], "queue_not_persisted");
    mode.store(PERSIST_UNKNOWN, Ordering::SeqCst);
    let unknown = harness
        .send("DELETE", &format!("/v1/sessions/{id}"), None)
        .await;
    assert_eq!(unknown.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unknown.json()["error"]["code"], "queue_commit_unknown");
    mode.store(PERSIST_OK, Ordering::SeqCst);

    // A cancelled first turn would end now and start the queued one.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        harness.provider.texts(),
        ["one"],
        "the queued turn did not start"
    );
    let session = harness.server.lookup(&id).expect("the session stays open");
    let snapshot = session.scheduler().snapshot();
    assert!(snapshot.running.is_some(), "the first turn still runs");
    assert_eq!(snapshot.waiting.len(), 1);
    assert_eq!(snapshot.waiting[0].id, queued_id);
    assert_eq!(
        session.ctrl.turn_queue().expect("journal").pending().len(),
        1
    );

    gate.cancel();
    assert_eq!(ends_of(SseReader::new(first)).await.2, "ok");
    let done = harness.wait_turn_done(&id, &queued_id).await;
    assert_eq!(done["status"], turn::TURN_OK, "{done}");
    assert_eq!(harness.provider.texts(), ["one", "two"]);
}

/// A direct turn posted while the scheduler runs a wake check waits for the
/// check and runs. The producer blocked in the mailbox's persistence hook
/// holds the mailbox lock, so the driver stays in the check, which reads the
/// mailbox, until the hook returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_direct_turn_posted_during_a_wake_check_waits_for_it() {
    let (harness, tasks) = wake_harness(Script {
        deltas: vec!["ok".to_string()],
        ..Script::default()
    });
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let (entered_sender, entered) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = std::sync::Mutex::new(released);
    tasks.notifications_inbox().set_persist(Box::new(move |_| {
        let _ = entered_sender.send(());
        let _ = released.lock().unwrap().recv();
        Err(PersistError::before("test"))
    }));
    let producer = {
        let tasks = Arc::clone(&tasks);
        std::thread::spawn(move || tasks.notifications().push(notification()))
    };
    entered
        .recv_timeout(Duration::from_secs(10))
        .expect("the producer holds the mailbox");
    // Ending the compaction claim starts a wake check that blocks.
    drop(
        session
            .scheduler()
            .claim(compaction_claim())
            .expect("an idle session admits a compaction"),
    );
    for _ in 0..2000 {
        if session.scheduler().snapshot().checking {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(session.scheduler().snapshot().checking);

    let (posted, ()) = tokio::join!(post_turn(&harness, &id, "direct", false), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.send(()).expect("the hook waits");
    });
    assert_eq!(posted.status(), StatusCode::OK, "the turn was refused");
    assert_eq!(ends_of(SseReader::new(posted)).await.2, "ok");
    producer.join().expect("the producer ends");
}

/// D2: the status `queued` count and the queue limit include restored turns
/// that wait for the first wake check.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restored_turns_count_in_the_status_and_toward_the_queue_limit() {
    let (journal, _mode) = journal_with();
    let tasks = Arc::new(otto_subagent::tasks::Tasks::new());
    let gate = CancellationToken::new();
    let mut harness = Harness::with(HarnessOptions {
        script: Script {
            deltas: vec!["ok".to_string()],
            gate: Some(gate.clone()),
            ..Script::default()
        },
        tasks: Some(Arc::clone(&tasks)),
        queue_journal: Some(journal),
        ..HarnessOptions::default()
    });
    stop_with_saved(
        &mut harness,
        &[
            saved("req-1", &restored_turn_id(1), "restored one"),
            saved("req-2", &restored_turn_id(2), "restored two"),
        ],
    )
    .await;
    tasks.notifications().push(notification());
    let id = harness.create().await;
    // The wake turn holds the session at the gate, so the restored turns
    // wait.
    harness.provider.wait_started(1).await;
    let mut status = SseReader::new(harness.raw("GET", "/v1/status", None, &[]).await);
    assert_eq!(
        status_snapshot(&mut status).await["sessions"][0]["queued"],
        2
    );

    let limit = otto_controller::turn_scheduler::MAX_QUEUED;
    for index in 0..limit - 2 {
        let queued = post_turn(&harness, &id, &format!("q{index}"), true).await;
        assert_eq!(queued.status(), StatusCode::OK, "queued turn {index}");
    }
    let full = harness
        .send(
            "POST",
            &format!("/v1/sessions/{id}/turns"),
            Some(r#"{"text":"late","queue":true}"#),
        )
        .await;
    assert_eq!(full.status, StatusCode::CONFLICT, "{}", full.body);
    assert_eq!(full.json()["error"]["code"], "queue_full");
    gate.cancel();
}

/// A restored turn can be cancelled before it runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_turn_can_be_cancelled_while_it_waits() {
    let (journal, _mode) = journal_with();
    let tasks = Arc::new(otto_subagent::tasks::Tasks::new());
    let gate = CancellationToken::new();
    let mut harness = Harness::with(HarnessOptions {
        script: Script {
            deltas: vec!["ok".to_string()],
            gate: Some(gate.clone()),
            ..Script::default()
        },
        tasks: Some(Arc::clone(&tasks)),
        queue_journal: Some(journal),
        ..HarnessOptions::default()
    });
    stop_with_saved(
        &mut harness,
        &[saved("req-1", &restored_turn_id(1), "restored")],
    )
    .await;
    tasks.notifications().push(notification());
    let id = harness.create().await;
    harness.provider.wait_started(1).await;

    let events = harness
        .raw(
            "GET",
            &format!("/v1/sessions/{id}/turns/{}/events", restored_turn_id(1)),
            None,
            &[],
        )
        .await;
    assert_eq!(events.status(), StatusCode::OK);
    let cancel = harness
        .send(
            "POST",
            &format!("/v1/sessions/{id}/turns/{}/cancel", restored_turn_id(1)),
            None,
        )
        .await;
    assert_eq!(cancel.status, StatusCode::ACCEPTED);
    let (_, last, status) = ends_of(SseReader::new(events)).await;
    assert_eq!((last.as_str(), status.as_str()), ("turn_end", "canceled"));
    gate.cancel();
    let session = harness.server.lookup(&id).expect("session");
    assert!(
        session
            .ctrl
            .turn_queue()
            .expect("journal")
            .pending()
            .is_empty(),
        "the cancellation removed the saved copy"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        harness.provider.texts().len(),
        1,
        "only the wake turn called the provider"
    );
}
