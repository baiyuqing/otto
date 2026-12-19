//! `failover::ownership`: the writer registry prunes dropped sessions on
//! `register` and `holds_writer`, and reports writer authority only while a
//! live registered session has a lease whose check succeeds.

use super::*;
use crate::failover::ownership::{self, WriterRegistry};
use crate::{SessionHandle, WriterOwnership};
use std::sync::atomic::AtomicBool;

/// A lease check that succeeds while `valid` is set.
#[derive(Debug)]
struct SwitchOwnership {
    valid: AtomicBool,
}

impl SwitchOwnership {
    fn new(valid: bool) -> Arc<Self> {
        Arc::new(Self {
            valid: AtomicBool::new(valid),
        })
    }

    fn set(&self, valid: bool) {
        self.valid.store(valid, Ordering::SeqCst);
    }
}

impl WriterOwnership for SwitchOwnership {
    fn check(&self) -> Result<(), String> {
        if self.valid.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err("session lease lost".into())
        }
    }

    fn release(&self) -> Result<(), String> {
        Ok(())
    }
}

/// A session in its own directory under `temp`, checked against `ownership`.
fn session(temp: &TempDir, name: &str, ownership: &Arc<SwitchOwnership>) -> Arc<dyn SessionHandle> {
    let workspace = temp.join(&format!("{name}-workspace"));
    fs::create_dir_all(&workspace).expect("create workspace");
    let store = Store::create(temp.join(&format!("{name}-root")), test_header(&workspace))
        .expect("create store");
    store.set_lease_check(Arc::clone(ownership) as Arc<dyn WriterOwnership>);
    Arc::new(store)
}

#[test]
fn register_keeps_live_sessions_and_prunes_dropped_ones() {
    let temp = TempDir::new();
    let ownership = SwitchOwnership::new(true);
    let registry = WriterRegistry::default();
    assert_eq!(registry.registered_for_test(), 0);

    let first = session(&temp, "first", &ownership);
    let second = session(&temp, "second", &ownership);
    registry.register(&first);
    registry.register(&second);
    assert_eq!(registry.registered_for_test(), 2);

    drop(first);
    let third = session(&temp, "third", &ownership);
    registry.register(&third);
    assert_eq!(registry.registered_for_test(), 2);
    drop((second, third));
}

#[test]
fn holds_writer_needs_a_live_session_whose_lease_check_succeeds() {
    let temp = TempDir::new();
    let registry = WriterRegistry::default();
    assert!(!registry.holds_writer());

    let lost = SwitchOwnership::new(false);
    let lost_session = session(&temp, "lost", &lost);
    registry.register(&lost_session);
    assert!(!registry.holds_writer());

    let valid = SwitchOwnership::new(true);
    let valid_session = session(&temp, "valid", &valid);
    registry.register(&valid_session);
    assert!(registry.holds_writer());

    valid.set(false);
    assert!(!registry.holds_writer());
    valid.set(true);
    assert!(registry.holds_writer());

    // A dropped session no longer counts and is pruned by the check itself.
    drop(valid_session);
    assert!(!registry.holds_writer());
    assert_eq!(registry.registered_for_test(), 1);
    drop(lost_session);
    assert!(!registry.holds_writer());
    assert_eq!(registry.registered_for_test(), 0);
}

/// The only test in this crate that uses the process-wide registry.
#[test]
fn the_process_registry_reports_the_registered_session() {
    let temp = TempDir::new();
    let ownership = SwitchOwnership::new(false);
    let handle = session(&temp, "global", &ownership);
    ownership::register_writer_session(&handle);
    assert!(!ownership::holds_writer_ownership());
    ownership.set(true);
    assert!(ownership::holds_writer_ownership());
    ownership.set(false);
    assert!(!ownership::holds_writer_ownership());
    drop(handle);
}
