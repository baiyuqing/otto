//! Outcome classification and request, environment and directory checks.

use tokio_util::sync::CancellationToken;

use crate::process::Outcome;
use crate::seatbelt::driver::checks::{
    bounded_execution_error, check_cancelled, denied_result, infrastructure_error,
    resolve_directory, successful, user_cache_directory, valid_environment,
};
use crate::{Error, UnavailableReason};

fn exited(code: i32) -> Outcome {
    Outcome {
        code,
        signaled: false,
        signal: String::new(),
    }
}

fn killed() -> Outcome {
    Outcome {
        code: -1,
        signaled: true,
        signal: "killed".to_string(),
    }
}

#[test]
fn only_a_zero_exit_without_a_signal_is_successful() {
    assert!(successful(&exited(0)));
    assert!(!successful(&exited(1)));
    assert!(!successful(&exited(-1)));
    assert!(!successful(&killed()));
    let signaled_zero = Outcome {
        signaled: true,
        ..exited(0)
    };
    assert!(!successful(&signaled_zero));
    let described_zero = Outcome {
        signal: "terminated".to_string(),
        ..exited(0)
    };
    assert!(!successful(&described_zero));
}

/// A denied probe is one that exited with a positive code: a zero exit, a
/// signal or a negative code is not a refusal.
#[test]
fn only_a_positive_exit_without_a_signal_is_a_denied_result() {
    assert!(denied_result(&exited(1)));
    assert!(denied_result(&exited(71)));
    assert!(!denied_result(&exited(0)));
    assert!(!denied_result(&exited(-1)));
    assert!(!denied_result(&killed()));
    let signaled_one = Outcome {
        signaled: true,
        ..exited(1)
    };
    assert!(!denied_result(&signaled_one));
    let described_one = Outcome {
        signal: "terminated".to_string(),
        ..exited(1)
    };
    assert!(!denied_result(&described_one));
}

#[test]
fn a_cancelled_token_is_reported_as_cancelled() {
    let token = CancellationToken::new();
    assert_eq!(check_cancelled(&token), Ok(()));
    token.cancel();
    assert_eq!(check_cancelled(&token), Err(Error::Cancelled));
}

#[test]
fn cancellation_and_closure_are_not_infrastructure_errors() {
    assert!(!infrastructure_error(&Error::Cancelled));
    assert!(!infrastructure_error(&Error::Closed));
    assert!(infrastructure_error(&Error::ChildWait));
    assert!(infrastructure_error(&Error::ChildLaunch));
    assert!(infrastructure_error(&Error::unavailable(
        UnavailableReason::SelfTestFailed
    )));
}

#[test]
fn manager_failures_are_bounded_to_cancelled_closed_or_runtime_failure() {
    let runtime = Err(Error::unavailable(UnavailableReason::RuntimeFailure));
    assert_eq!(bounded_execution_error(Ok(())), Ok(()));
    assert_eq!(
        bounded_execution_error(Err(Error::Cancelled)),
        Err(Error::Cancelled)
    );
    assert_eq!(
        bounded_execution_error(Err(Error::Closed)),
        Err(Error::Closed)
    );
    assert_eq!(bounded_execution_error(Err(Error::ChildWait)), runtime);
    assert_eq!(bounded_execution_error(Err(Error::ChildLaunch)), runtime);
    assert_eq!(bounded_execution_error(Err(Error::InvalidRequest)), runtime);
}

#[test]
fn environment_entries_need_posix_names_and_no_duplicates() {
    let valid = |entries: &[&str]| {
        valid_environment(
            &entries
                .iter()
                .map(|entry| (*entry).to_string())
                .collect::<Vec<_>>(),
        )
    };
    assert!(valid(&[]));
    assert!(valid(&["PATH=/usr/bin", "_PRIVATE=1", "A1_B=", "Z=x=y"]));
    for invalid in [
        &["1A=x"][..],
        &["-A=x"],
        &["=x"],
        &["A-B=x"],
        &["A.B=x"],
        &["NO_EQUALS"],
        &["A=x\0y"],
        &["PATH=/a", "PATH=/b"],
        &["A=1", "B=2", "A=3"],
    ] {
        assert!(!valid(invalid), "{invalid:?} was accepted");
    }
}

#[test]
fn resolve_directory_returns_the_canonical_directory_and_refuses_files() {
    let root = tempfile::TempDir::new().expect("temp root");
    let canonical = std::fs::canonicalize(root.path()).expect("canonical root");
    let directory = canonical.join("directory");
    std::fs::create_dir(&directory).expect("directory");
    let file = canonical.join("file");
    std::fs::write(&file, "x").expect("file");
    let link = canonical.join("link");
    std::os::unix::fs::symlink(&directory, &link).expect("symlink");

    let text = |path: &std::path::Path| path.to_str().expect("path text").to_string();
    assert_eq!(resolve_directory(&text(&directory)), Some(text(&directory)));
    assert_eq!(
        resolve_directory(&text(&link)),
        Some(text(&directory)),
        "a symlink resolves to its canonical target"
    );
    assert_eq!(resolve_directory(&text(&file)), None);
    assert_eq!(resolve_directory(&text(&canonical.join("missing"))), None);
    assert_eq!(resolve_directory("relative"), None);
}

/// The platform user cache directory is `$HOME/Library/Caches` for an
/// absolute `$HOME`. The case of a relative or empty `$HOME` runs in a child
/// process; see `host_probes`.
#[test]
fn the_user_cache_directory_is_below_an_absolute_home() {
    let expected = std::env::var("HOME")
        .ok()
        .filter(|home| home.starts_with('/'))
        .map(|home| format!("{home}/Library/Caches"));
    assert_eq!(user_cache_directory(), expected);
}
