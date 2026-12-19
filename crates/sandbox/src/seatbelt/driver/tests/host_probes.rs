//! Host checks that depend on the process environment or on the sandbox the
//! test process runs in. Those cases re-run one test of this binary as a
//! child process with a changed `HOME` or under `sandbox-exec`.

use std::process::{Command, Output};

use crate::seatbelt::driver::checks::user_cache_directory;
use crate::seatbelt::driver::{REQUIRE_SEATBELT_ENV, skip_seatbelt_test, unavailable_reason};

/// Names the test a child process runs; the child asserts instead of
/// spawning again.
const CHILD_ENV: &str = "OTTO_SANDBOX_HOST_PROBE_CHILD";

/// The libtest name of `function` in this module, without the crate name.
fn test_name(function: &str) -> String {
    let module = module_path!();
    let module = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{module}::{function}")
}

/// Runs the test `name` of this binary in `command`, which already holds the
/// program and any leading arguments, and returns its output.
fn run_child(mut command: Command, name: &str) -> Output {
    command
        .args(["--exact", name, "--nocapture", "--test-threads", "1"])
        .env(CHILD_ENV, name)
        .output()
        .expect("run the test binary as a child")
}

/// Fails unless the child ran exactly the one requested test and it passed.
fn assert_child_passed(output: &Output, label: &str) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed"),
        "{label}: {}\nstdout:\n{stdout}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn current_exe() -> std::path::PathBuf {
    std::env::current_exe().expect("test binary path")
}

/// A `HOME` that is unset, empty or relative yields no user cache directory.
#[test]
fn the_user_cache_directory_needs_an_absolute_home() {
    let name = test_name("the_user_cache_directory_needs_an_absolute_home");
    if std::env::var(CHILD_ENV).as_deref() == Ok(name.as_str()) {
        assert_eq!(user_cache_directory(), None);
        return;
    }
    for (label, home) in [
        ("unset HOME", None),
        ("empty HOME", Some("")),
        ("relative HOME", Some("relative-home")),
    ] {
        let mut command = Command::new(current_exe());
        match home {
            Some(value) => command.env("HOME", value),
            None => command.env_remove("HOME"),
        };
        assert_child_passed(&run_child(command, &name), label);
    }
}

/// Under a sandbox that refuses to run `/usr/bin/true`, the availability
/// probe reports that `sandbox-exec` rejected its permissive profile.
#[test]
fn the_availability_probe_reports_a_refused_probe() {
    let name = test_name("the_availability_probe_reports_a_refused_probe");
    if std::env::var(CHILD_ENV).as_deref() == Ok(name.as_str()) {
        let reason = unavailable_reason().expect("the probe must fail in this sandbox");
        assert!(
            reason.contains("rejected the permissive probe profile"),
            "{reason}"
        );
        return;
    }
    if let Some(reason) = unavailable_reason() {
        skip_seatbelt_test("the_availability_probe_reports_a_refused_probe", &reason);
        return;
    }
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .args([
            "-p",
            r#"(version 1)(allow default)(deny process-exec (literal "/usr/bin/true"))"#,
        ])
        .arg(current_exe());
    assert_child_passed(&run_child(command, &name), "nested availability probe");
}

/// `skip_seatbelt_test` panics with the test name and reason when
/// `OTTO_REQUIRE_SEATBELT=1`, and only prints otherwise.
#[test]
fn skip_seatbelt_test_fails_only_when_seatbelt_is_required() {
    let required = std::env::var(REQUIRE_SEATBELT_ENV).as_deref() == Ok("1");
    let result = std::panic::catch_unwind(|| {
        skip_seatbelt_test("probe-test-name", "probe-reason");
    });
    if required {
        let payload = result.expect_err("a required Seatbelt test must not skip");
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        assert!(
            message.contains("probe-test-name") && message.contains("probe-reason"),
            "{message}"
        );
    } else {
        assert!(
            result.is_ok(),
            "a skip without the requirement must not panic"
        );
    }
}
