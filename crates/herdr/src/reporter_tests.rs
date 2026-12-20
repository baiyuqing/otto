//! Wire-level tests of [`Reporter`]. A `UnixListener` on a temporary path
//! stands in for the Herdr socket and hands every request the reporter writes
//! to the test, in the order the reporter wrote them. No Herdr server and no
//! host environment variable is involved.

use super::*;

use otto_core::approval::{
    ApplicationState, Authority, Kind, ReviewMetadata, ReviewStatus, Scope, State as ApprovalState,
    Subject,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixListener;

/// The bound on every read from the test socket, so a reporter that sends
/// nothing fails the test instead of blocking it.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// The idle debounce the tests start the reporter with.
const DEBOUNCE: Duration = Duration::from_millis(20);
const PANE: &str = "w1:p1";

/// The test side of the Herdr socket.
struct Peer {
    socket_path: PathBuf,
    requests: mpsc::UnboundedReceiver<Value>,
    /// Keeps the socket directory alive for the test's lifetime.
    _dir: tempfile::TempDir,
}

fn peer() -> Peer {
    // A short name under the system temp directory: macOS limits a Unix
    // socket path to 104 bytes.
    let dir = tempfile::Builder::new()
        .prefix("hd")
        .tempdir()
        .expect("create the socket directory");
    let socket_path = dir.path().join("h.sock");
    let listener = UnixListener::bind(&socket_path).expect("bind the test socket");
    let (tx, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        // The reporter writes one request per connection and connects again
        // only after the previous write, so reading the connections one at a
        // time in accept order returns the requests in the order sent.
        while let Ok((stream, _)) = listener.accept().await {
            let mut line = String::new();
            let mut reader = BufReader::new(stream);
            let read = reader.read_line(&mut line);
            let request = match tokio::time::timeout(READ_TIMEOUT, read).await {
                Ok(Ok(_)) => {
                    serde_json::from_str(&line).unwrap_or_else(|_| json!({ "unparsed": line }))
                }
                _ => json!({ "unread": true }),
            };
            if tx.send(request).is_err() {
                break;
            }
        }
    });
    Peer {
        socket_path,
        requests,
        _dir: dir,
    }
}

impl Peer {
    fn start(&self) -> Arc<Reporter> {
        let config = Config {
            pane_id: PANE.to_owned(),
            socket_path: self.socket_path.clone(),
        };
        Reporter::start_with_debounce(config, DEBOUNCE)
    }

    async fn next(&mut self) -> Value {
        tokio::time::timeout(READ_TIMEOUT, self.requests.recv())
            .await
            .expect("a request within 10 s")
            .expect("the test socket stays open")
    }

    /// The `params` of the next request, which must use `method`.
    async fn expect(&mut self, method: &str) -> Value {
        let request = self.next().await;
        assert_eq!(request["method"], method, "unexpected request {request}");
        request["params"].clone()
    }

    /// Releases the pane and checks that the release is the next request, so
    /// that nothing else was sent before it.
    async fn expect_release(&mut self, reporter: &Reporter) {
        reporter.release().await;
        let params = self.expect("pane.release_agent").await;
        assert_eq!(
            params,
            json!({ "pane_id": PANE, "source": "custom:otto", "agent": "otto" })
        );
    }
}

fn seq(params: &Value) -> u64 {
    params["seq"].as_u64().expect("seq is an unsigned integer")
}

fn agent_report(state: &str, seq: u64) -> Value {
    json!({
        "pane_id": PANE,
        "source": "custom:otto",
        "agent": "otto",
        "state": state,
        "seq": seq,
    })
}

fn session(id: &str) -> SessionRef {
    SessionRef {
        id: id.to_owned(),
        path: format!("/tmp/otto/{id}.jsonl"),
    }
}

fn session_report(session: &SessionRef, seq: u64) -> Value {
    json!({
        "pane_id": PANE,
        "source": "custom:otto",
        "agent": "otto",
        "seq": seq,
        "agent_session_id": session.id,
        "agent_session_path": session.path,
        "resume_argv": ["otto", "--resume", session.path],
    })
}

/// An `approval_changed` event for a request titled `  Run make  `.
fn approval(state: ApprovalState, review: Option<ReviewStatus>) -> Event {
    let request = ApprovalRequest {
        options: vec![],
        schema_version: 1,
        id: "a1".into(),
        revision: 1,
        kind: Kind::Authorization,
        authority: Authority::Bounded,
        scope: Scope {
            workspace: "/work".into(),
            session_id: "s-1".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: Subject {
            tool_call_id: "call".into(),
            source: "sandbox".into(),
            id: "effect".into(),
            version: "1".into(),
            details: "details".into(),
        },
        title: "  Run make  ".into(),
        reason: String::new(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state,
        decision: None,
        application: ApplicationState::NotRequired,
        application_error: String::new(),
        review: review.map(|status| ReviewMetadata {
            status,
            assessment: None,
            settings_revision: 1,
            evidence_digest: "evidence".into(),
            policy_digest: "policy".into(),
        }),
    };
    Event::ApprovalChanged {
        request: Box::new(request),
    }
}

fn wall_clock_nanos() -> u64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after 1970");
    u64::try_from(elapsed.as_nanos()).expect("nanoseconds fit in u64")
}

#[tokio::test]
async fn debug_prints_only_the_type_name() {
    let peer = peer();
    let reporter = peer.start();
    reporter.ready(&session("s-1"));
    assert_eq!(format!("{reporter:?}"), "herdr::Reporter");
}

#[tokio::test]
async fn every_request_is_one_json_line_with_a_source_and_time_id() {
    let mut peer = peer();
    let before = wall_clock_nanos();
    let reporter = peer.start();
    reporter.ready(&session("s-1"));
    let request = peer.next().await;
    let after = wall_clock_nanos();

    let keys: Vec<&str> = request
        .as_object()
        .expect("the request is a JSON object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["id", "method", "params"]);
    assert_eq!(request["method"], "pane.report_agent");
    let id = request["id"].as_str().expect("the id is a string");
    let sent = id
        .strip_prefix("custom:otto:")
        .and_then(|nanos| nanos.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("the id {id} is `custom:otto:<nanoseconds>`"));
    assert!(
        (before..=after).contains(&sent),
        "the id time {sent} lies between {before} and {after}"
    );
}

#[tokio::test]
async fn ready_claims_the_pane_as_idle_and_reports_the_session_once() {
    let mut peer = peer();
    let reporter = peer.start();
    let current = session("s-1");

    reporter.ready(&current);
    let claim = peer.expect("pane.report_agent").await;
    assert_eq!(claim, agent_report("idle", seq(&claim)));
    let reference = peer.expect("pane.report_agent_session").await;
    assert_eq!(
        reference,
        session_report(&current, seq(&claim)),
        "both requests of the announcement carry its seq"
    );

    // The first turn reports the state change only: `ready` already sent this
    // session reference.
    reporter.observe(&Event::AgentStarted, &current);
    let working = peer.expect("pane.report_agent").await;
    assert_eq!(working, agent_report("working", seq(&working)));
    assert!(seq(&working) > seq(&claim));
    peer.expect_release(&reporter).await;
}

#[tokio::test]
async fn a_turn_reports_working_the_session_and_a_debounced_idle() {
    let mut peer = peer();
    let reporter = peer.start();
    let first = session("s-1");

    reporter.observe(&Event::AgentStarted, &first);
    let working = peer.expect("pane.report_agent").await;
    assert_eq!(working, agent_report("working", seq(&working)));
    let reference = peer.expect("pane.report_agent_session").await;
    assert_eq!(reference, session_report(&first, seq(&reference)));

    // A repeated start and an event without lifecycle meaning send nothing,
    // so the next request is the idle of the finished run.
    reporter.observe(&Event::AgentStarted, &first);
    reporter.observe(
        &Event::TextDelta {
            text: "hello".into(),
        },
        &first,
    );
    reporter.observe(&Event::AgentFinished, &first);
    let idle = peer.expect("pane.report_agent").await;
    assert_eq!(idle, agent_report("idle", seq(&idle)));

    // The next run of the same session changes the state and not the session.
    reporter.observe(&Event::AgentStarted, &first);
    let resumed = peer.expect("pane.report_agent").await;
    assert_eq!(resumed, agent_report("working", seq(&resumed)));

    // A different session while working changes only the session reference.
    let second = session("s-2");
    reporter.observe(&Event::AgentStarted, &second);
    let switched = peer.expect("pane.report_agent_session").await;
    assert_eq!(switched, session_report(&second, seq(&switched)));

    let seqs = [&working, &reference, &idle, &resumed, &switched].map(seq);
    assert!(
        seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "every report has a higher seq than the one before it: {seqs:?}"
    );
    peer.expect_release(&reporter).await;
}

#[tokio::test]
async fn a_pending_approval_blocks_with_its_title_and_the_decision_resumes() {
    let mut peer = peer();
    let reporter = peer.start();
    let current = session("s-1");
    reporter.observe(&Event::AgentStarted, &current);
    peer.expect("pane.report_agent").await;
    peer.expect("pane.report_agent_session").await;

    reporter.observe(&approval(ApprovalState::Pending, None), &current);
    let blocked = peer.expect("pane.report_agent").await;
    let mut expected = agent_report("blocked", seq(&blocked));
    expected["message"] = json!("Run make");
    assert_eq!(blocked, expected, "the trimmed title is the message");

    reporter.observe(&approval(ApprovalState::Approved, None), &current);
    let resumed = peer.expect("pane.report_agent").await;
    assert_eq!(resumed, agent_report("working", seq(&resumed)));
    assert!(seq(&resumed) > seq(&blocked));
    peer.expect_release(&reporter).await;
}

#[tokio::test]
async fn approval_changes_that_never_blocked_the_pane_send_nothing() {
    let mut peer = peer();
    let reporter = peer.start();
    let current = session("s-1");
    reporter.ready(&current);
    peer.expect("pane.report_agent").await;
    peer.expect("pane.report_agent_session").await;

    // An automatic review in progress does not block the pane, and a
    // decision for a request that did not block it does not report `working`.
    reporter.observe(
        &approval(ApprovalState::Pending, Some(ReviewStatus::Reviewing)),
        &current,
    );
    reporter.observe(&approval(ApprovalState::Approved, None), &current);
    peer.expect_release(&reporter).await;
}

#[tokio::test]
async fn metadata_follows_the_claim_and_is_sent_again_only_on_change() {
    let mut peer = peer();
    let reporter = peer.start();
    let manual = Metadata {
        model: "claude-sonnet-5-5".to_owned(),
        approval: Some(ApprovalMode::Manual),
    };
    let auto = Metadata {
        approval: Some(ApprovalMode::Auto),
        ..manual.clone()
    };

    reporter.ready(&session("s-1"));
    reporter.report_metadata(&manual);
    reporter.report_metadata(&manual);
    reporter.report_metadata(&auto);

    let claim = peer.expect("pane.report_agent").await;
    peer.expect("pane.report_agent_session").await;
    let first = peer.expect("pane.report_metadata").await;
    assert_eq!(
        first,
        json!({
            "pane_id": PANE,
            "source": "custom:otto",
            "agent": "otto",
            "seq": seq(&first),
            "state_labels": { "blocked": "needs approval" },
            "tokens": { "model": "claude-sonnet-5-5", "approval": "manual" },
        })
    );
    // The repeated `manual` metadata is not sent; the change to `auto` is.
    let second = peer.expect("pane.report_metadata").await;
    assert_eq!(
        second["tokens"],
        json!({ "model": "claude-sonnet-5-5", "approval": "auto" })
    );
    assert!(seq(&claim) < seq(&first) && seq(&first) < seq(&second));
    peer.expect_release(&reporter).await;
}

/// The first seq comes from the wall clock, so a reporter started later in
/// the same pane, such as a restarted Otto, reports above every seq of the
/// reporter before it.
#[tokio::test]
async fn a_later_reporter_in_the_same_pane_starts_above_the_earlier_seqs() {
    let mut peer = peer();
    let current = session("s-1");

    let earlier = peer.start();
    earlier.ready(&current);
    earlier.observe(&Event::AgentStarted, &current);
    peer.expect("pane.report_agent").await;
    peer.expect("pane.report_agent_session").await;
    let last = peer.expect("pane.report_agent").await;
    peer.expect_release(&earlier).await;

    let later = peer.start();
    later.ready(&current);
    let claim = peer.expect("pane.report_agent").await;
    assert!(
        seq(&claim) > seq(&last),
        "the later claim {} is above the earlier {}",
        seq(&claim),
        seq(&last)
    );
}
