//! Unit tests of the fault decorators: `FaultyTransport` forwards
//! notifications and the server-stop answer of the transport it wraps, and
//! `FaultyDriver` forwards `execute` and `close` of the driver it wraps,
//! unless a rule fails the call first.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use otto_faults::{Fault, FaultError, FaultPlan, Rule, Trigger};
use otto_mcp::{CallError, Outbound, Transport, jsonrpc};
use otto_sandbox::{
    Capabilities, Driver, DriverId, Error, ExitStatus, Request, Streams, WriteScope,
};

use super::mcp::{FaultyTransport, McpOp};
use super::sandbox::{FaultyDriver, SandboxOp};

/// A transport that records the notifications it sends.
struct RecordingTransport {
    notified: Arc<Mutex<Vec<String>>>,
    notify_result: Result<(), CallError>,
    stops_server: bool,
}

#[async_trait::async_trait]
impl Transport for RecordingTransport {
    async fn request(
        &self,
        outbound: Outbound,
        _cancel: &CancellationToken,
    ) -> Result<Result<Value, jsonrpc::RpcError>, CallError> {
        Ok(Ok(json!({ "method": outbound.method })))
    }

    async fn notify(&self, outbound: Outbound) -> Result<(), CallError> {
        self.notified.lock().unwrap().push(outbound.method);
        self.notify_result.clone()
    }

    fn timeout_stops_server(&self) -> bool {
        self.stops_server
    }

    async fn close(&self) {}
}

fn transport(
    notify_result: Result<(), CallError>,
    stops_server: bool,
    plan: Arc<FaultPlan<McpOp>>,
) -> (FaultyTransport, Arc<Mutex<Vec<String>>>) {
    let notified = Arc::new(Mutex::new(Vec::new()));
    let inner = RecordingTransport {
        notified: Arc::clone(&notified),
        notify_result,
        stops_server,
    };
    (FaultyTransport::new(Box::new(inner), plan), notified)
}

fn initialized() -> Outbound {
    Outbound {
        method: "notifications/initialized".into(),
        params: json!({}),
        era: None,
    }
}

#[tokio::test]
async fn a_notification_without_a_fault_returns_the_inner_result() {
    let (faulty, notified) = transport(
        Err(CallError::Transport("inner transport closed".into())),
        false,
        FaultPlan::none(),
    );

    assert_eq!(
        faulty.notify(initialized()).await,
        Err(CallError::Transport("inner transport closed".into()))
    );
    assert_eq!(*notified.lock().unwrap(), ["notifications/initialized"]);
}

#[tokio::test]
async fn a_notification_failed_before_the_call_is_not_sent() {
    let plan = FaultPlan::new(vec![Rule::new(
        McpOp::Notify,
        Trigger::Nth(1),
        Fault::Before(FaultError::Kind(std::io::ErrorKind::BrokenPipe)),
    )]);
    let (faulty, notified) = transport(Ok(()), false, plan.clone());

    assert_eq!(
        faulty.notify(initialized()).await,
        Err(CallError::Transport("injected fault".into()))
    );
    assert!(notified.lock().unwrap().is_empty());
    assert_eq!(faulty.notify(initialized()).await, Ok(()));
    assert_eq!(*notified.lock().unwrap(), ["notifications/initialized"]);
    plan.assert_all_fired();
}

#[tokio::test]
async fn a_notification_failed_after_the_call_was_sent() {
    let plan = FaultPlan::new(vec![Rule::new(
        McpOp::Notify,
        Trigger::Nth(1),
        Fault::After(FaultError::Kind(std::io::ErrorKind::BrokenPipe)),
    )]);
    let (faulty, notified) = transport(Ok(()), false, plan.clone());

    assert_eq!(
        faulty.notify(initialized()).await,
        Err(CallError::Transport("injected fault".into()))
    );
    assert_eq!(*notified.lock().unwrap(), ["notifications/initialized"]);
    plan.assert_all_fired();
}

#[test]
fn the_server_stop_answer_is_the_inner_transports() {
    for stops_server in [false, true] {
        let (faulty, _) = transport(Ok(()), stops_server, FaultPlan::none());
        assert_eq!(faulty.timeout_stops_server(), stops_server);
    }
}

/// A driver that records the programs it runs and returns fixed results.
struct RecordingDriver {
    programs: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Driver for RecordingDriver {
    fn id(&self) -> DriverId {
        DriverId::new("recording")
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn execute(
        &self,
        request: Request,
        _streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        self.programs
            .lock()
            .unwrap()
            .push(request.argv.first().cloned().unwrap_or_default());
        (
            ExitStatus {
                code: 7,
                ..ExitStatus::default()
            },
            Err(Error::ChildWait),
        )
    }

    fn close(&self) -> Result<(), Error> {
        Err(Error::ChildTerminate)
    }
}

fn driver(plan: Arc<FaultPlan<SandboxOp>>) -> (FaultyDriver, Arc<Mutex<Vec<String>>>) {
    let programs = Arc::new(Mutex::new(Vec::new()));
    let inner = RecordingDriver {
        programs: Arc::clone(&programs),
    };
    (FaultyDriver::new(Arc::new(inner), plan), programs)
}

fn request(program: &str) -> Request {
    Request {
        argv: vec![program.to_string(), "-c".into(), "true".into()],
        stdin: None,
        dir: PathBuf::from("/"),
        env: Vec::new(),
        report_denials: false,
        network_destination: None,
        session_destinations: Vec::new(),
        write_scope: WriteScope::Workspace,
    }
}

async fn execute(driver: &FaultyDriver, program: &str) -> (ExitStatus, Result<(), Error>) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    driver
        .execute(
            request(program),
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn execute_without_a_fault_returns_the_inner_result() {
    let (faulty, programs) = driver(FaultPlan::none());

    let (status, result) = execute(&faulty, "/bin/sh").await;

    assert_eq!(
        status,
        ExitStatus {
            code: 7,
            ..ExitStatus::default()
        }
    );
    assert_eq!(result, Err(Error::ChildWait));
    assert_eq!(*programs.lock().unwrap(), ["/bin/sh"]);
}

#[tokio::test]
async fn execute_failed_before_the_launch_runs_nothing() {
    let plan = FaultPlan::new(vec![Rule::new(
        SandboxOp::Execute,
        Trigger::Nth(1),
        Fault::Before(FaultError::Os(libc::EAGAIN)),
    )]);
    let (faulty, programs) = driver(plan.clone());

    let (status, result) = execute(&faulty, "/bin/sh").await;

    assert_eq!(status, ExitStatus::default());
    assert_eq!(result, Err(Error::ChildLaunch));
    assert!(programs.lock().unwrap().is_empty());
    let (status, _) = execute(&faulty, "/bin/sh").await;
    assert_eq!(status.code, 7, "the second call reaches the inner driver");
    plan.assert_all_fired();
}

#[test]
fn close_returns_the_inner_drivers_result() {
    let (faulty, _) = driver(FaultPlan::none());
    assert_eq!(faulty.close(), Err(Error::ChildTerminate));
    assert_eq!(faulty.id(), DriverId::new("recording"));
}
