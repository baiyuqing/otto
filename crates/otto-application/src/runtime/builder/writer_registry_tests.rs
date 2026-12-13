//! The writer registry tracks live session handles. The registry is in
//! `otto_session::failover::ownership` and the in-memory handle is here, so the
//! tests sit in `otto-application`.

use super::MemoryHandle;
use otto_core::session::Header;
use otto_session::SessionHandle;
use otto_session::WriterOwnership;
use otto_session::failover::ownership::WriterRegistry;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug)]
struct FakeOwnership(AtomicBool);

impl WriterOwnership for FakeOwnership {
    fn check(&self) -> Result<(), String> {
        self.0
            .load(Ordering::SeqCst)
            .then_some(())
            .ok_or_else(|| "writer released".to_string())
    }

    fn release(&self) -> Result<(), String> {
        self.0.store(false, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn tracks_any_live_backend_writer_and_ignores_released_or_dropped_handles() {
    let registry = WriterRegistry::default();
    let ownership = Arc::new(FakeOwnership(AtomicBool::new(true)));
    let handle: Arc<dyn SessionHandle> = Arc::new(MemoryHandle::with_writer_ownership(
        Header::default(),
        ownership.clone() as Arc<dyn WriterOwnership>,
    ));
    registry.register(&handle);
    assert!(registry.holds_writer());

    ownership.release().expect("release");
    assert!(!registry.holds_writer());

    drop(handle);
    assert!(!registry.holds_writer());
}

#[test]
fn register_drops_handles_that_no_longer_exist() {
    let registry = WriterRegistry::default();
    let dropped: Arc<dyn SessionHandle> = Arc::new(MemoryHandle::new(Header::default()));
    registry.register(&dropped);
    drop(dropped);
    let live: Arc<dyn SessionHandle> = Arc::new(MemoryHandle::new(Header::default()));
    registry.register(&live);
    assert_eq!(registry.registered_for_test(), 1);
}
