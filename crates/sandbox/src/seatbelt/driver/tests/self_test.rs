//! `open` argument checks and the startup self-test under real
//! `sandbox-exec`.

use super::*;

/// `/usr/bin/perl` loads `libperl.dylib` from below this directory, so a
/// profile that denies reading it makes the allowed-write probe, which runs
/// Perl, fail.
const PERL_LIBRARY: &str = "/System/Library/Perl";

fn text(path: &std::path::Path) -> String {
    path.to_str().expect("path text").to_string()
}

/// Separate 0700 canonical directories for `open`.
struct Directories {
    _root: tempfile::TempDir,
    workspace: std::path::PathBuf,
    home: std::path::PathBuf,
    cache: std::path::PathBuf,
}

fn directories() -> Directories {
    use std::os::unix::fs::PermissionsExt as _;

    let root = tempfile::TempDir::new().expect("temp root");
    let base = std::fs::canonicalize(root.path()).expect("canonical root");
    let directory = |name: &str| {
        let path = base.join(name);
        std::fs::create_dir_all(&path).expect("directory");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("directory mode");
        path
    };
    Directories {
        workspace: directory("workspace"),
        home: directory("host-home"),
        cache: directory("user-cache"),
        _root: root,
    }
}

fn options(directories: &Directories, shell: &str) -> Options {
    Options {
        workspace: text(&directories.workspace),
        workspaces: vec![text(&directories.workspace)],
        shell: shell.to_string(),
        home: text(&directories.home),
        cache_base: text(&directories.cache),
        network: Some(NetworkMode::Deny),
        ..Options::default()
    }
}

/// The `open` contract: a shell that is not a canonical executable regular
/// file is `InvalidShell`, checked before any private state is created.
#[tokio::test]
async fn open_refuses_a_shell_that_is_not_an_executable_regular_file() {
    use std::os::unix::fs::PermissionsExt as _;

    let directories = directories();
    let plain = directories.workspace.join("not-executable");
    std::fs::write(&plain, "#!/bin/sh\n").expect("plain file");
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).expect("mode");
    let missing = directories.workspace.join("missing");
    for (label, shell) in [
        ("directory", text(&directories.workspace)),
        ("regular file without an execute bit", text(&plain)),
        ("missing file", text(&missing)),
        ("relative path", "sh".to_string()),
    ] {
        let error = SeatbeltDriver::open(options(&directories, &shell), &CancellationToken::new())
            .await
            .expect_err(label);
        assert_eq!(
            error,
            Error::unavailable(UnavailableReason::InvalidShell),
            "{label}"
        );
    }
    let state_entries = std::fs::read_dir(&directories.cache)
        .expect("cache base")
        .count();
    assert_eq!(state_entries, 0, "a refused shell created private state");
}

#[tokio::test]
async fn open_fails_when_a_startup_probe_fails() {
    if let Some(reason) = super::super::unavailable_reason() {
        super::super::skip_seatbelt_test("open_fails_when_a_startup_probe_fails", &reason);
        return;
    }
    let directories = directories();
    let error = SeatbeltDriver::open(
        Options {
            deny_read_paths: vec![PERL_LIBRARY.to_string()],
            ..options(&directories, "/bin/sh")
        },
        &CancellationToken::new(),
    )
    .await
    .expect_err("the allowed-write probe cannot run Perl");
    assert_eq!(error, Error::unavailable(UnavailableReason::SelfTestFailed));
    let state_entries = std::fs::read_dir(&directories.cache)
        .expect("cache base")
        .count();
    assert_eq!(state_entries, 0, "a failed open left private state behind");
}

/// The `reconfigure` contract: when the self-test fails under the new
/// profile, the previous text is written back and the driver keeps working
/// with the previous options.
#[tokio::test]
async fn a_reconfigure_that_fails_the_self_test_restores_the_previous_profile() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let before = std::fs::read(&fixture.driver.profile_path).expect("profile");
    let outside = text(&fixture.outside);
    let error = fixture
        .driver
        .reconfigure(
            Vec::new(),
            vec![outside.clone(), PERL_LIBRARY.to_string()],
            vec![text(&fixture.workspace)],
            NetworkMode::Allow,
            &CancellationToken::new(),
        )
        .await
        .expect_err("the allowed-write probe cannot run Perl");
    assert_eq!(error, Error::unavailable(UnavailableReason::SelfTestFailed));
    assert_eq!(
        std::fs::read(&fixture.driver.profile_path).expect("profile"),
        before
    );
    assert_eq!(fixture.driver.deny_read_paths(), vec![outside]);
    assert_eq!(fixture.driver.network(), Some(NetworkMode::Deny));
    let (ok, output) = run_script(&fixture, "printf ok").await;
    assert!(
        ok && output == "ok",
        "the driver must keep running: {output:?}"
    );
}
