use super::*;
use std::sync::Mutex;
use std::time::Duration;

use crate::{Error, ExitStatus};

/// Records the request and replays configured output and status.
struct Replay {
    requests: Mutex<Vec<Request>>,
    stdout: Vec<Vec<u8>>,
    stderr: Vec<u8>,
    status: ExitStatus,
    result: Result<(), Error>,
}

impl Replay {
    fn new(stdout: Vec<Vec<u8>>) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            stdout,
            stderr: Vec::new(),
            status: ExitStatus::default(),
            result: Ok(()),
        }
    }
}

#[async_trait::async_trait]
impl CommandExecutor for Replay {
    async fn execute(
        &self,
        request: Request,
        streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        self.requests.lock().unwrap().push(request);
        for chunk in &self.stdout {
            streams.stdout.write_all(chunk).expect("stdout write");
        }
        streams
            .stderr
            .write_all(&self.stderr)
            .expect("stderr write");
        (self.status.clone(), self.result.clone())
    }
}

async fn git(replay: Replay) -> (Option<String>, Arc<Replay>) {
    let replay = Arc::new(replay);
    let executor: Arc<dyn CommandExecutor> = replay.clone();
    let output = run_git(
        &executor,
        "/workspace/repo",
        &["PATH=/usr/bin".to_string(), "LC_ALL=C".to_string()],
        &WriteScope::PrivateOnly,
        &["status", "--porcelain"],
        tokio::time::Instant::now() + Duration::from_secs(60),
        &CancellationToken::new(),
    )
    .await;
    (output, replay)
}

#[tokio::test]
async fn the_request_runs_git_with_fsmonitor_disabled_in_the_given_directory() {
    let (output, replay) = git(Replay::new(vec![b" M a.rs\n".to_vec()])).await;
    assert_eq!(output.as_deref(), Some(" M a.rs\n"));
    let requests = replay.requests.lock().unwrap();
    assert_eq!(
        requests.as_slice(),
        &[Request {
            argv: ["git", "-c", "core.fsmonitor=false", "status", "--porcelain"]
                .map(String::from)
                .to_vec(),
            stdin: None,
            dir: "/workspace/repo".into(),
            env: vec!["PATH=/usr/bin".into(), "LC_ALL=C".into()],
            report_denials: false,
            network_destination: None,
            session_destinations: Vec::new(),
            write_scope: WriteScope::PrivateOnly,
        }]
    );
}

#[tokio::test]
async fn standard_error_is_discarded() {
    let mut replay = Replay::new(vec![b"out".to_vec()]);
    replay.stderr = b"warning".to_vec();
    assert_eq!(git(replay).await.0.as_deref(), Some("out"));
}

#[tokio::test]
async fn output_of_exactly_12_kib_is_returned_in_full() {
    let cap = 12 * 1024;
    let (output, _) = git(Replay::new(vec![vec![b'a'; cap]])).await;
    assert_eq!(output.map(|text| text.len()), Some(cap));

    // The same total split across writes, the last one filling the cap.
    let (output, _) = git(Replay::new(vec![vec![b'b'; cap - 1], vec![b'c']])).await;
    let output = output.expect("output at the cap");
    assert_eq!(output.len(), cap);
    assert!(output.ends_with("bc"));
}

#[tokio::test]
async fn output_over_12_kib_returns_none() {
    let cap = 12 * 1024;
    for (name, chunks) in [
        ("one write", vec![vec![b'a'; cap + 1]]),
        (
            "a byte past a full buffer",
            vec![vec![b'a'; cap], vec![b'b']],
        ),
        (
            "a write crossing the cap",
            vec![vec![b'a'; cap - 1], vec![b'b'; 2]],
        ),
    ] {
        assert_eq!(git(Replay::new(chunks)).await.0, None, "{name}");
    }
}

#[tokio::test]
async fn a_failed_or_signalled_git_returns_none() {
    let failed = ExitStatus {
        code: 128,
        ..ExitStatus::default()
    };
    let signalled = ExitStatus {
        code: 0,
        signaled: true,
        signal: "killed".into(),
        ..ExitStatus::default()
    };
    for (name, status) in [("exit 128", failed), ("signalled", signalled)] {
        let mut replay = Replay::new(vec![b"partial".to_vec()]);
        replay.status = status;
        assert_eq!(git(replay).await.0, None, "{name}");
    }
    let mut replay = Replay::new(vec![b"partial".to_vec()]);
    replay.result = Err(Error::ChildWait);
    assert_eq!(git(replay).await.0, None, "execution error");
}
