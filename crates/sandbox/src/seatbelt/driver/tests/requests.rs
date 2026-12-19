//! Request validation, the reported options, poisoning and close under real
//! `sandbox-exec`.

use super::*;
use crate::{Driver as _, ExitStatus, Request, Streams};

/// What one execution returned and wrote.
struct Run {
    status: ExitStatus,
    result: Result<(), Error>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn execute(fixture: &Reconfigure, request: Request) -> Run {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let (status, result) = fixture
        .driver
        .execute(
            request,
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &CancellationToken::new(),
        )
        .await;
    Run {
        status,
        result,
        stdout,
        stderr,
    }
}

/// `/bin/sh -c script` in the workspace with a minimal environment.
fn shell_request(fixture: &Reconfigure, script: &str) -> Request {
    Request {
        argv: vec!["/bin/sh".to_string(), "-c".to_string(), script.to_string()],
        dir: fixture.workspace.clone(),
        env: vec!["PATH=/usr/bin:/bin".to_string()],
        ..Default::default()
    }
}

fn text(path: &std::path::Path) -> String {
    path.to_str().expect("path text").to_string()
}

/// Creates `path` and its parents at mode 0700.
fn private_directory(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(path).expect("directory");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("mode");
}

/// The request contract in `Request`: a non-empty argv without NUL, `NAME=VALUE`
/// entries with POSIX-ish unique names, and an existing canonical directory
/// inside the workspace. Each violation is refused before anything runs.
#[tokio::test]
async fn requests_outside_the_request_contract_are_refused_before_running() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let plain_file = fixture.workspace.join("plain-file");
    std::fs::write(&plain_file, "x").expect("plain file");
    let base = shell_request(&fixture, "printf ran");
    let cases = [
        (
            "empty argv",
            Request {
                argv: Vec::new(),
                ..base.clone()
            },
        ),
        (
            "NUL in an argument",
            Request {
                argv: vec![
                    "/bin/sh".to_string(),
                    "-c".to_string(),
                    "printf ran\0".to_string(),
                ],
                ..base.clone()
            },
        ),
        (
            "environment name starting with a digit",
            Request {
                env: vec!["PATH=/usr/bin:/bin".to_string(), "1BAD=x".to_string()],
                ..base.clone()
            },
        ),
        (
            "duplicate environment name",
            Request {
                env: vec!["PATH=/usr/bin:/bin".to_string(), "PATH=/bin".to_string()],
                ..base.clone()
            },
        ),
        (
            "directory outside the workspace",
            Request {
                dir: fixture.outside.clone(),
                ..base.clone()
            },
        ),
        (
            "directory that is a regular file",
            Request {
                dir: plain_file,
                ..base.clone()
            },
        ),
        (
            "directory spelled with a dot component",
            Request {
                dir: fixture.workspace.join("."),
                ..base.clone()
            },
        ),
    ];
    for (label, request) in cases {
        let run = execute(&fixture, request).await;
        assert_eq!(run.result, Err(Error::InvalidRequest), "{label}");
        assert_eq!(run.status, ExitStatus::default(), "{label}");
        assert!(run.stdout.is_empty(), "{label}: {:?}", run.stdout);
    }
    let run = execute(&fixture, base).await;
    assert_eq!(run.result, Ok(()), "a refused request must not poison");
    assert_eq!(run.stdout, b"ran");
}

/// The module contract: a stderr line starting `sandbox-exec:` is withheld,
/// fails the execution as a runtime failure, and poisons the driver so later
/// executions and reconfigurations are refused.
#[tokio::test]
async fn a_sandbox_exec_diagnostic_poisons_the_driver() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let runtime = Err(Error::unavailable(UnavailableReason::RuntimeFailure));
    let run = execute(
        &fixture,
        shell_request(&fixture, "printf 'sandbox-exec: injected\\n' >&2; exit 3"),
    )
    .await;
    assert_eq!(run.result, runtime);
    assert_eq!(run.status, ExitStatus::default());
    assert!(run.stderr.is_empty(), "{:?}", run.stderr);

    let run = execute(&fixture, shell_request(&fixture, "printf ran")).await;
    assert_eq!(run.result, runtime, "a poisoned driver must refuse to run");
    assert!(run.stdout.is_empty(), "{:?}", run.stdout);
    let reconfigured = fixture
        .driver
        .reconfigure(
            Vec::new(),
            Vec::new(),
            vec![text(&fixture.workspace)],
            NetworkMode::Deny,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(reconfigured, runtime);
}

#[tokio::test]
async fn the_reported_options_follow_open_and_reconfigure() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let workspace = text(&fixture.workspace);
    let outside = text(&fixture.outside);
    assert_eq!(
        format!("{:?}", fixture.driver),
        "SeatbeltDriver { network: Some(Deny), .. }"
    );
    assert!(fixture.driver.read_paths().is_empty());
    assert_eq!(fixture.driver.deny_read_paths(), vec![outside.clone()]);
    assert_eq!(fixture.driver.workspaces(), vec![workspace.clone()]);
    assert!(fixture.driver.inert_read_paths().is_empty());
    assert!(fixture.driver.skipped_deny_paths().is_empty());

    let home = fixture.visible.parent().expect("host home").to_path_buf();
    let inert = home.join("inert");
    private_directory(&inert);
    let other = home.parent().expect("base").join("other-worktree");
    private_directory(&other);
    fixture
        .driver
        .reconfigure(
            vec![text(&inert)],
            Vec::new(),
            vec![workspace.clone(), text(&other)],
            NetworkMode::Deny,
            &CancellationToken::new(),
        )
        .await
        .expect("reconfigure");

    assert_eq!(fixture.driver.read_paths(), vec![text(&inert)]);
    assert_eq!(
        fixture.driver.inert_read_paths(),
        vec![text(&inert)],
        "a read path below no denied path is inert"
    );
    assert!(fixture.driver.deny_read_paths().is_empty());
    assert_eq!(fixture.driver.workspaces(), vec![workspace, text(&other)]);
    let note = fixture.outside.join("note");
    let (readable, output) = run_script(&fixture, &format!("cat '{}'", note.display())).await;
    assert!(
        readable && output == "outside-contents",
        "a removed denylist entry must become readable"
    );
    let target = other.join("written");
    let (written, _) = run_script(&fixture, &format!("printf x > '{}'", target.display())).await;
    assert!(written, "a new worktree root must be writable");
    assert_eq!(std::fs::read(&target).expect("written file"), b"x");
}

/// A built-in denylist entry that contains the workspace is left out of the
/// profile and reported as `~/<entry>`.
#[tokio::test]
async fn a_built_in_entry_containing_the_workspace_is_reported_as_skipped() {
    if let Some(reason) = super::super::unavailable_reason() {
        super::super::skip_seatbelt_test(
            "a_built_in_entry_containing_the_workspace_is_reported_as_skipped",
            &reason,
        );
        return;
    }
    let root = tempfile::TempDir::new().expect("temp root");
    let base = std::fs::canonicalize(root.path()).expect("canonical root");
    let home = base.join("home");
    let workspace = home.join(".aws/work");
    for path in [&home, &home.join(".aws"), &workspace, &base.join("cache")] {
        private_directory(path);
    }
    let driver = SeatbeltDriver::open(
        Options {
            workspace: text(&workspace),
            workspaces: vec![text(&workspace)],
            shell: "/bin/sh".to_string(),
            home: text(&home),
            cache_base: text(&base.join("cache")),
            network: Some(NetworkMode::Allow),
            ..Options::default()
        },
        &CancellationToken::new(),
    )
    .await
    .expect("seatbelt open");
    assert_eq!(driver.skipped_deny_paths(), vec!["~/.aws".to_string()]);
    assert_eq!(
        format!("{driver:?}"),
        "SeatbeltDriver { network: Some(Allow), .. }"
    );
    crate::Driver::close(&driver).expect("close");
}

#[tokio::test]
async fn close_stops_the_denial_monitor() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let Some(monitor) = fixture.driver.monitor.as_ref().filter(|m| m.running()) else {
        super::super::skip_seatbelt_test(
            "close_stops_the_denial_monitor",
            "`log stream` could not start",
        );
        return;
    };
    fixture.driver.close().expect("close");
    let mut stopped = false;
    for _ in 0..200 {
        if !monitor.running() {
            stopped = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(stopped, "the monitor still runs 20 s after close");
}
