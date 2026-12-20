//! Unit tests of `Storage::with_sessions`.

use super::*;

#[test]
fn with_sessions_serves_the_given_session_repository_beside_the_default_domains() {
    let sessions: Arc<dyn SessionRepository> = Arc::new(otto_session::PosixSessionRepository::new(
        Arc::new(otto_fs::PosixDriver),
        otto_session::lease::new_keeper(),
    ));
    let storage = Storage::with_sessions(Arc::clone(&sessions));

    assert!(Arc::ptr_eq(&storage.shared_sessions(), &sessions));
    assert!(std::ptr::addr_eq(storage.sessions(), sessions.as_ref()));

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("approvals.db");
    storage
        .approvals(&path)
        .expect("default SQLite approvals store");
    assert!(path.exists());
}
