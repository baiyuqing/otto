use super::*;
use crate::info::{SandboxMode, SandboxNetwork};

fn seatbelt(network: SandboxNetwork) -> SandboxInfo {
    SandboxInfo {
        mode: SandboxMode::Seatbelt,
        network,
        bash_available: true,
        ..SandboxInfo::default()
    }
}

#[tokio::test]
async fn the_fake_reports_its_state_and_counts_every_reload() {
    let (control, calls) = FakeSandbox::new(
        seatbelt(SandboxNetwork::Denied),
        seatbelt(SandboxNetwork::Allowed),
        None,
    );
    assert_eq!(control.info(), seatbelt(SandboxNetwork::Denied));
    assert_eq!(control.read_denylist(), None);
    assert_eq!(
        control.reload().await,
        Ok(seatbelt(SandboxNetwork::Allowed))
    );
    assert_eq!(
        control.reload().await,
        Ok(seatbelt(SandboxNetwork::Allowed))
    );
    assert_eq!(*calls.lock().unwrap(), 2);
    // `info` keeps the configured state; the fake does not apply a reload.
    assert_eq!(control.info(), seatbelt(SandboxNetwork::Denied));
}

#[tokio::test]
async fn a_failing_fake_returns_its_message_and_still_counts() {
    let (control, calls) = FakeSandbox::new(
        seatbelt(SandboxNetwork::Denied),
        seatbelt(SandboxNetwork::Allowed),
        Some("reload failed"),
    );
    assert_eq!(control.reload().await, Err("reload failed".to_string()));
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[tokio::test]
async fn the_fake_with_a_denylist_returns_it() {
    let denylist = ReadDenylist::new("/home/someone", vec!["~/private".into()]);
    let (control, calls) =
        FakeSandbox::with_read_denylist(seatbelt(SandboxNetwork::Denied), denylist.clone());
    assert_eq!(control.read_denylist(), Some(denylist));
    assert_eq!(control.reload().await, Ok(seatbelt(SandboxNetwork::Denied)));
    assert_eq!(*calls.lock().unwrap(), 1);
}
