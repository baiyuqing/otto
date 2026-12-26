use tempfile::TempDir;

use super::tests::{printf_ok, unavailable_runtime, usable_runtime};
use super::{RELOAD_UNAVAILABLE, SandboxSwitch, log_proxy_failures};

#[test]
fn proxy_failures_log_only_fixed_codes() {
    let capture = crate::fixtures::CapturedLog::default();
    let logger = capture.logger();
    log_proxy_failures(&logger, &[]);
    assert!(capture.text().is_empty());

    log_proxy_failures(&logger, &["dns_resolution_failed", "upstream_timeout"]);
    let output = capture.text();
    assert_eq!(output.lines().count(), 1);
    assert!(output.ends_with(
        " level=WARN msg=sandbox_proxy_failure codes=dns_resolution_failed,upstream_timeout\n"
    ));
}

#[tokio::test]
async fn a_reload_needs_a_usable_current_runtime() {
    let home = TempDir::new().expect("home");
    let control = SandboxSwitch::new(unavailable_runtime(&home).await);

    let error = control
        .reload(usable_runtime(&home, &[]).await)
        .await
        .expect_err("a refused reload");
    assert_eq!(error, RELOAD_UNAVAILABLE);
}

#[tokio::test]
async fn a_closed_switch_runs_nothing_and_reloads_nothing() {
    let home = TempDir::new().expect("home");
    let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
    control.close().await.expect("close");
    control.close().await.expect("close is idempotent");

    let (result, _) = printf_ok(&control, &home).await;
    assert!(result.is_err(), "a closed switch must not run commands");

    let error = control
        .reload(usable_runtime(&home, &[]).await)
        .await
        .expect_err("a refused reload");
    assert_eq!(error, RELOAD_UNAVAILABLE);
}
