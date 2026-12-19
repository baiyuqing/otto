//! Tests for the fence action of [`new_keeper`]: losing the lease stops the
//! process with [`FENCED_EXIT_STATUS`].

use super::*;

const FENCE_TEST_CHILD: &str = "OTTO_SESSION_FENCE_TEST_CHILD";

/// The fence action calls `_exit`, so the scenario runs in a re-executed test
/// binary. The parent creates the session directory and removes it, since
/// `_exit` in the child skips every destructor.
#[test]
fn the_production_keeper_exits_with_the_fenced_status() {
    if let Some(dir) = std::env::var_os(FENCE_TEST_CHILD) {
        fence_scenario(Path::new(&dir));
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let name = otto_faults::crash::name_of(&|| {});
    let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", &name, "--nocapture", "--test-threads=1"])
        .env(FENCE_TEST_CHILD, tmp.path())
        .output()
        .expect("run the fence scenario process");
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert_eq!(
        child.status.code(),
        Some(FENCED_EXIT_STATUS),
        "stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        stdout.contains("lease acquired in the fence scenario"),
        "the child did not reach the fence: {stdout}"
    );
}

fn fence_scenario(dir: &Path) {
    let session_path = dir.join("s.jsonl");
    create_lease_dir(&session_path, 6).unwrap();
    let keeper = new_keeper();
    let (lease, _) = Lease::acquire_with_keeper(&session_path, &keeper).unwrap();
    println!("lease acquired in the fence scenario");
    keeper.fence(&lease, "fenced by the test".to_string());
    println!("the fence action returned");
}
