//! Denial reporting across invocations of a single driver.

#![cfg(target_os = "macos")]

use std::time::Duration;

use super::{reconfigure_fixture, run_status};

#[tokio::test]
async fn overlapping_invocations_only_report_their_own_denials() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    if !fixture.driver.monitor.as_ref().is_some_and(|m| m.running()) {
        super::super::skip_seatbelt_test(
            "overlapping_invocations_only_report_their_own_denials",
            "`log stream` could not start",
        );
        return;
    }

    let warmup = fixture.outside.join("note");
    let warmup_command = format!("cat '{}'", warmup.display());
    let warmup_target = warmup.to_str().expect("warmup path");
    // The monitor may have spawned before its log stream starts delivering.
    let mut ready = false;
    for _ in 0..10 {
        let status = run_status(&fixture, &warmup_command, true).await;
        if status.denials.iter().any(|d| d.target == warmup_target) {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(ready, "the monitor did not receive the warmup denial");

    let left = fixture.outside.join("left");
    let right = fixture.outside.join("right");
    for path in [&left, &right] {
        std::fs::write(path, "outside").expect("create denied file");
    }
    // Each command reaches its denied read before either command can exit.
    let script = |path: &std::path::Path, marker: &str, peer: &str| {
        format!(
            "cat '{}' && exit 3; : > '{marker}' || exit 4; \
             for i in 1 2 3 4 5; do [ -f '{peer}' ] && exit 7; sleep 1; done; exit 5",
            path.display()
        )
    };
    let left_script = script(&left, "left-ready", "right-ready");
    let right_script = script(&right, "right-ready", "left-ready");
    let (left_status, right_status) = tokio::join!(
        run_status(&fixture, &left_script, true),
        run_status(&fixture, &right_script, true),
    );
    for (status, own, other) in [(left_status, &left, &right), (right_status, &right, &left)] {
        assert_eq!(status.code, 7, "the commands did not overlap as intended");
        let own = own.to_str().expect("own path");
        let other = other.to_str().expect("peer path");
        assert!(
            status.denials.iter().any(|d| d.target == own),
            "missing own denial: {:?}",
            status.denials,
        );
        assert!(
            status.denials.iter().all(|d| d.target != other),
            "reported peer denial: {:?}",
            status.denials,
        );
    }
}

#[tokio::test]
async fn successful_invocation_does_not_report_denials() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let path = fixture.outside.join("note");
    let script = format!("cat '{}' && exit 3; exit 0", path.display());
    let status = run_status(&fixture, &script, true).await;
    assert_eq!(status.code, 0, "the denied read must not succeed");
    assert!(status.denials.is_empty());
    assert_eq!(status.denials_omitted, 0);
}
