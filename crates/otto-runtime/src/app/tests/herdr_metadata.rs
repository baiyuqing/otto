//! Herdr display metadata reported through the real controller: after the
//! pane claim, after a model switch and after an approval mode change.

use super::*;
use otto_platform::herdr::{Config, Reporter};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

/// Accepts connections like the Herdr socket and forwards parsed requests.
fn fake_herdr(dir: &std::path::Path) -> (Config, mpsc::UnboundedReceiver<Value>) {
    let socket_path = dir.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).expect("bind the fake Herdr socket");
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Ok(request) = serde_json::from_str::<Value>(&line) {
                        let _ = tx.send(request);
                    }
                }
            });
        }
    });
    let config = Config {
        pane_id: "w1:p1".to_owned(),
        socket_path,
    };
    (config, rx)
}

/// The next request, in arrival order.
async fn next(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("a report within 5s")
        .expect("the fake Herdr stays open")
}

#[tokio::test]
async fn the_controller_reports_its_model_and_approval_mode_when_they_change() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let socket_dir = tempfile::tempdir().expect("socket dir");
    let controller = controller(workspace.path(), sessions.path()).await;
    let (config, mut requests) = fake_herdr(socket_dir.path());

    let before = controller.info();
    controller.install_herdr(Reporter::start(config));

    // The claim comes first; metadata follows it.
    let claim = next(&mut requests).await;
    assert_eq!(claim["method"], "pane.report_agent");
    let first = next(&mut requests).await;
    assert_eq!(first["method"], "pane.report_metadata");
    let mode = serde_json::to_value(before.approval_mode).unwrap();
    assert_eq!(first["params"]["tokens"]["model"], before.model.as_str());
    assert_eq!(first["params"]["tokens"]["approval"], mode);
    assert_eq!(first["params"]["state_labels"]["blocked"], "needs approval");

    controller
        .switch_model("beta/gpt-beta")
        .await
        .expect("switch");
    let switched = next(&mut requests).await;
    assert_eq!(switched["method"], "pane.report_metadata");
    assert_eq!(switched["params"]["tokens"]["model"], "gpt-beta");
    assert_eq!(switched["params"]["tokens"]["approval"], mode);

    let target = if before.approval_mode == ApprovalMode::Manual {
        "yolo"
    } else {
        "manual"
    };
    controller.permissions_command(target).expect("permissions");
    let changed = next(&mut requests).await;
    assert_eq!(changed["method"], "pane.report_metadata");
    assert_eq!(changed["params"]["tokens"]["model"], "gpt-beta");
    assert_eq!(changed["params"]["tokens"]["approval"], target);
    assert!(changed["params"]["seq"].as_u64() > switched["params"]["seq"].as_u64());

    // Re-applying the same mode changes nothing, so nothing is sent.
    controller.permissions_command(target).expect("permissions");
    let quiet = tokio::time::timeout(std::time::Duration::from_millis(300), requests.recv()).await;
    assert!(quiet.is_err(), "unchanged metadata is not repeated");
}
