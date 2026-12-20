//! `Driver` task bookkeeping: shutdown waits for admitted writes, and dropping
//! the driver aborts every read that is still running, including reads
//! submitted before later requests and reads still running after a drain.

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Uri};
use axum::response::Response;
use tokio::sync::{mpsc as channel, oneshot};

use super::*;
use otto_http_client::Client;

/// Sends on drop, so a test sees when serve's handler future was dropped.
struct DropSignal(Option<oneshot::Sender<()>>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}

/// Signals of the one blocked read: `started` when its handler runs and
/// `dropped` when the handler future is dropped.
struct BlockedRead {
    started: channel::UnboundedReceiver<()>,
    dropped: oneshot::Receiver<()>,
}

/// A serve stand-in: `GET /v1/config/providers` (the models read) never
/// answers, a rename and the session read answer at once.
fn serve_stand_in() -> (Arc<Remote>, BlockedRead) {
    let (started_tx, started) = channel::unbounded_channel();
    let (dropped_tx, dropped) = oneshot::channel();
    let dropped_tx = Arc::new(Mutex::new(Some(dropped_tx)));
    let app = Router::new().fallback(move |method: Method, uri: Uri| {
        let started_tx = started_tx.clone();
        let dropped_tx = dropped_tx.clone();
        async move {
            if uri.path() == "/v1/config/providers" {
                let _signal = DropSignal(dropped_tx.lock().unwrap().take());
                let _ = started_tx.send(());
                std::future::pending::<()>().await;
            }
            let body = match (method.as_str(), uri.path()) {
                ("GET", "/v1/sessions/s1") => r#"{"id":"s1","workspace":"/work"}"#,
                _ => "{}",
            };
            Response::builder()
                .status(200)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap()
        }
    });
    let remote = Remote::for_client(Client::in_process(app), "s1");
    (Arc::new(remote), BlockedRead { started, dropped })
}

fn ticket(surface: u64) -> Ticket {
    Ticket {
        workspace: "/work".into(),
        session: "s1".into(),
        surface,
        generation: 1,
    }
}

/// Waits until the blocked read's handler runs.
async fn wait_started(read: &mut BlockedRead) {
    tokio::time::timeout(Duration::from_secs(2), read.started.recv())
        .await
        .expect("the models read reached serve")
        .expect("stand-in keeps its sender");
}

/// Whether the blocked read's handler future was dropped within two seconds.
/// The request's own timeout is five seconds, so a drop seen here is the
/// driver's abort.
async fn aborted(read: BlockedRead) -> bool {
    tokio::time::timeout(Duration::from_secs(2), read.dropped)
        .await
        .is_ok()
}

#[tokio::test]
async fn shutdown_waits_for_a_write_submitted_just_before_it() {
    let (remote, _read) = serve_stand_in();
    let mut driver = Driver::new(Connection::Attach(remote));
    driver.submit(
        ticket(0),
        Request::Command(Command::Rename("release".into())),
    );
    // Nothing has run yet on this current-thread runtime: only the drain's
    // wait lets the write task run.
    let completions = driver.drain_pending_writes().await;
    assert_eq!(completions.len(), 1);
    let completion = &completions[0];
    assert!(completion.mutation);
    assert_eq!(completion.ticket, ticket(0));
    assert!(
        matches!(&completion.result, Ok(Reply::Operation { message, history: None, prompt: None, .. }) if message == "Session name: release"),
        "{:?}",
        completion.result
    );
    assert!(driver.try_next().is_none());
}

#[tokio::test]
async fn shutdown_does_not_wait_for_a_running_read() {
    let (remote, mut read) = serve_stand_in();
    let mut driver = Driver::new(Connection::Attach(remote));
    driver.submit(ticket(0), Request::Models);
    wait_started(&mut read).await;
    let completions = tokio::time::timeout(Duration::from_secs(1), driver.drain_pending_writes())
        .await
        .expect("the drain does not wait for a read");
    assert!(completions.is_empty());
}

#[tokio::test]
async fn dropping_the_driver_aborts_a_running_read() {
    let (remote, mut read) = serve_stand_in();
    let mut driver = Driver::new(Connection::Attach(remote));
    driver.submit(ticket(0), Request::Models);
    wait_started(&mut read).await;
    drop(driver);
    assert!(aborted(read).await, "the running read was not aborted");
}

#[tokio::test]
async fn a_later_submission_keeps_the_running_read_for_the_abort() {
    let (remote, mut read) = serve_stand_in();
    let mut driver = Driver::new(Connection::Attach(remote));
    driver.submit(ticket(0), Request::Models);
    wait_started(&mut read).await;
    driver.submit(
        ticket(1),
        Request::Command(Command::Rename("release".into())),
    );
    let completion = tokio::time::timeout(Duration::from_secs(2), driver.next())
        .await
        .expect("the rename completes");
    assert!(completion.mutation);
    drop(driver);
    assert!(aborted(read).await, "the running read was not aborted");
}

#[tokio::test]
async fn a_drain_keeps_the_running_read_for_the_abort() {
    let (remote, mut read) = serve_stand_in();
    let mut driver = Driver::new(Connection::Attach(remote));
    driver.submit(ticket(0), Request::Models);
    wait_started(&mut read).await;
    assert!(driver.drain_pending_writes().await.is_empty());
    drop(driver);
    assert!(aborted(read).await, "the running read was not aborted");
}
