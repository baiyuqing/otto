//! Tests for `Servers::status`, `Servers::mark_failed` and
//! `watch_project_trust`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use otto_tool::project_guard::Guard;

use super::test_support::connected_client;
use super::*;

fn row(name: &str, transport: &'static str, state: ServerState) -> ServerStatus {
    ServerStatus {
        name: name.to_string(),
        transport,
        era: Some(Era::Modern),
        state,
    }
}

#[test]
fn status_returns_every_row_in_push_order() {
    let servers = Servers::default();
    servers.push(
        row("alpha", "stdio", ServerState::Connected { tools: 2 }),
        None,
    );
    servers.push(row("beta", "http", ServerState::NeedsLogin), None);
    assert_eq!(
        servers.status(),
        vec![
            row("alpha", "stdio", ServerState::Connected { tools: 2 }),
            row("beta", "http", ServerState::NeedsLogin),
        ]
    );
}

#[test]
fn mark_failed_changes_only_the_named_row() {
    let servers = Servers::default();
    servers.push(
        row("alpha", "stdio", ServerState::Connected { tools: 2 }),
        None,
    );
    servers.push(
        row("beta", "http", ServerState::Connected { tools: 1 }),
        None,
    );

    servers.mark_failed("beta", "package content changed");
    servers.mark_failed("missing", "ignored");

    assert_eq!(
        servers.status(),
        vec![
            row("alpha", "stdio", ServerState::Connected { tools: 2 }),
            row(
                "beta",
                "http",
                ServerState::Failed("package content changed".to_string())
            ),
        ]
    );
}

/// A guard that checks no project trust, so `valid` holds.
fn trusted_guard() -> Guard {
    Guard {
        home: "/unused".into(),
        workspace: "/unused".into(),
        user: "/unused".into(),
        check_trust: false,
        expected_digest: None,
        require_sandbox: false,
    }
}

/// A guard that checks project trust against an empty home directory, which
/// holds no trust grant, so `valid` fails.
fn revoked_guard(home: &Path) -> Guard {
    Guard {
        home: home.to_path_buf(),
        workspace: home.join("workspace"),
        user: home.join(".config/otto/config.toml"),
        check_trust: true,
        expected_digest: Some("sha256:0000".to_string()),
        require_sandbox: false,
    }
}

async fn watched_servers(guard: &Guard) -> (Arc<Servers>, Arc<AtomicBool>) {
    let closed = Arc::new(AtomicBool::new(false));
    let client = connected_client("srv", closed.clone()).await;
    let servers = Arc::new(Servers::default());
    servers.push(
        row("srv", "stdio", ServerState::Connected { tools: 0 }),
        Some(Arc::new(client)),
    );
    watch_project_trust(guard, &servers);
    (servers, closed)
}

#[tokio::test(start_paused = true)]
async fn watch_project_trust_closes_the_servers_once_trust_is_revoked() {
    let home = tempfile::tempdir().expect("tempdir");
    let guard = revoked_guard(home.path());
    assert!(!guard.valid(), "precondition: the guard is invalid");
    let (_servers, closed) = watched_servers(&guard).await;

    tokio::time::timeout(Duration::from_secs(5), async {
        while !closed.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the client was closed within 5 s of paused time");
}

#[tokio::test(start_paused = true)]
async fn watch_project_trust_keeps_the_servers_while_trust_holds() {
    let guard = trusted_guard();
    assert!(guard.valid(), "precondition: the guard is valid");
    let (_servers, closed) = watched_servers(&guard).await;

    // Six 500 ms checks run in 3 s of paused time.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        !closed.load(Ordering::SeqCst),
        "a valid guard closed the client"
    );
}
