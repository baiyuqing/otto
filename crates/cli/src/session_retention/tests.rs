use std::fs::{self, File, FileTimes};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{Semaphore, mpsc};
use tokio::time::Instant;

use super::*;

#[tokio::test(start_paused = true)]
async fn sweeps_at_startup_and_repeats_without_catch_up() {
    let parent = CancellationToken::new();
    let (scans, mut started) = mpsc::unbounded_channel();
    let launched = Instant::now();
    let worker = SessionRetention::start_worker(&parent, move |_| {
        let scans = scans.clone();
        async move {
            scans.send(Instant::now()).unwrap();
            tokio::time::sleep(3 * CADENCE).await;
        }
    })
    .await;

    assert_eq!(started.try_recv().unwrap(), launched);
    let first_periodic = started.recv().await.unwrap();
    assert_eq!(first_periodic - launched, 4 * CADENCE);
    let next_periodic = started.recv().await.unwrap();
    assert_eq!(next_periodic - first_periodic, 4 * CADENCE);
    worker.stop().await;
    assert!(started.recv().await.is_none());
    assert!(!parent.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn cancellation_joins_the_pass_in_progress_and_prevents_another() {
    let parent = CancellationToken::new();
    let (scans, mut started) = mpsc::unbounded_channel();
    let release = Arc::new(Semaphore::new(1));
    let completed = Arc::new(AtomicUsize::new(0));
    let worker = SessionRetention::start_worker(&parent, {
        let release = Arc::clone(&release);
        let completed = Arc::clone(&completed);
        move |_| {
            let release = Arc::clone(&release);
            let completed = Arc::clone(&completed);
            let scans = scans.clone();
            async move {
                scans.send(()).unwrap();
                release.acquire().await.unwrap().forget();
                completed.fetch_add(1, Ordering::Relaxed);
            }
        }
    })
    .await;
    assert!(started.try_recv().is_ok());
    assert!(started.recv().await.is_some());
    parent.cancel();
    let stopped = tokio::spawn(worker.stop());
    tokio::task::yield_now().await;
    assert!(!stopped.is_finished());
    release.add_permits(1);
    stopped.await.unwrap();
    assert_eq!(completed.load(Ordering::Relaxed), 2);
    assert!(started.recv().await.is_none());
}

#[test]
fn same_root_scans_coalesce_but_unrelated_roots_can_scan() {
    let root = PathBuf::from("fixture-sessions");
    let first = RootPass::try_begin(root.clone()).unwrap();
    assert!(RootPass::try_begin(root.clone()).is_none());
    assert!(RootPass::try_begin(PathBuf::from("other-fixture-sessions")).is_some());
    drop(first);
    assert!(RootPass::try_begin(root).is_some());
}

/// Writes an expired session journal under `root` and returns its path.
fn stale_journal(root: &Path) -> PathBuf {
    let workspace = root.join("0123456789abcdef0123456789abcdef");
    fs::create_dir_all(&workspace).unwrap();
    let journal = workspace.join("11111111111111111111111111111111.jsonl");
    fs::write(
        &journal,
        concat!(
            r#"{"type":"session","version":3,"id":"11111111111111111111111111111111","timestamp":"2020-01-01T00:00:00Z","cwd":"/synthetic-workspace"}"#,
            "\n"
        ),
    )
    .unwrap();
    File::open(&journal)
        .unwrap()
        .set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(8 * 86400)),
        )
        .unwrap();
    journal
}

#[tokio::test]
async fn startup_expires_only_from_the_enabled_fixture_root() {
    let fixture = tempfile::tempdir().unwrap();
    let enabled = fixture.path().join("enabled-sessions");
    let disabled = fixture.path().join("disabled-sessions");
    let enabled_journal = stale_journal(&enabled);
    let disabled_journal = stale_journal(&disabled);
    let parent = CancellationToken::new();
    let logger = Arc::new(Logger::discard());
    assert!(
        SessionRetention::start(&disabled, &logger, true, &parent)
            .await
            .is_none()
    );
    let worker = SessionRetention::start(&enabled, &logger, false, &parent)
        .await
        .unwrap();
    assert!(!enabled_journal.exists());
    assert!(disabled_journal.exists());
    worker.stop().await;
}

#[tokio::test]
async fn scanning_a_missing_fixture_does_not_create_directories() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("sessions");
    let log_path = fixture.path().join("retention.log");
    let logger = Arc::new(Logger::new(Box::new(File::create(&log_path).unwrap())));
    let worker = SessionRetention::start(&root, &logger, false, &CancellationToken::new())
        .await
        .unwrap();
    worker.stop().await;
    assert!(!root.exists());
    assert_eq!(
        fs::read(&log_path).unwrap(),
        b"",
        "an empty scan is not a warning"
    );
}

#[tokio::test]
async fn a_session_that_cannot_be_removed_is_logged_as_an_incomplete_pass() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("sessions");
    let workspace = root.join("0123456789abcdef0123456789abcdef");
    let journal = stale_journal(&root);
    let log_path = fixture.path().join("retention.log");
    let logger = Arc::new(Logger::new(Box::new(File::create(&log_path).unwrap())));
    // Entries of a directory without write permission cannot be removed.
    fs::set_permissions(&workspace, fs::Permissions::from_mode(0o500)).unwrap();
    let worker = SessionRetention::start(&root, &logger, false, &CancellationToken::new())
        .await
        .unwrap();
    worker.stop().await;
    fs::set_permissions(&workspace, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(journal.exists());
    let log = fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("session retention pass incomplete"), "{log}");
}
