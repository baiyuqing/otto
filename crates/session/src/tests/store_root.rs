//! Session root creation over a fault-injecting driver, lease ownership on
//! drop and through `set_lease_check`, the store's `Debug` text, and the
//! session id and transcript path helpers of the crate root.

use super::*;
use otto_transcript::PiError;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

/// Creates a lazy store whose session root is `<temp>/fault-root` over a
/// driver with `rules`, and creates its file. Returns the creation result
/// after asserting that every rule fired.
fn create_under_faults(temp: &TempDir, rules: Vec<Rule<FileOp>>) -> Result<Store, PiError> {
    let workspace = temp.join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let plan = FaultPlan::new(rules);
    let driver = FaultyFileDriver::new(Arc::new(PosixDriver), Arc::clone(&plan));
    let result = Store::create_lazy_with_driver(
        temp.join("fault-root"),
        test_header(&workspace),
        Arc::new(driver),
    )
    .and_then(|store| {
        store.lock()?.ensure_file()?;
        Ok(store)
    });
    plan.assert_all_fired();
    result
}

#[test]
fn a_session_root_that_cannot_be_opened_for_a_reason_other_than_absence_fails_creation() {
    let temp = TempDir::new();
    fs::create_dir(temp.join("fault-root")).unwrap();
    let error = create_under_faults(
        &temp,
        vec![
            Rule::new(
                FileOp::OpenRoot,
                Trigger::Always,
                Fault::Before(FaultError::Os(libc::EIO)),
            )
            .filter(Filter::NameSuffix("/fault-root")),
        ],
    )
    .expect_err("EIO opening the root fails creation");
    assert!(error.to_string().contains("open session root"), "{error}");
    assert!(error.to_string().contains("os error 5"), "{error}");
}

#[test]
fn a_session_root_created_concurrently_after_a_not_found_open_is_used() {
    let temp = TempDir::new();
    // The root exists, but the first open reports it missing: the store then
    // creates it, sees AlreadyExists, and opens the existing directory.
    fs::create_dir(temp.join("fault-root")).unwrap();
    let store = create_under_faults(
        &temp,
        vec![
            Rule::new(
                FileOp::OpenRoot,
                Trigger::Nth(1),
                Fault::Before(FaultError::Kind(std::io::ErrorKind::NotFound)),
            )
            .filter(Filter::NameSuffix("/fault-root")),
        ],
    )
    .expect("creation uses the existing root");
    assert!(Path::new(&store.path()).is_file());
    assert!(
        store
            .path()
            .starts_with(&*temp.join("fault-root").to_string_lossy())
    );
}

#[test]
fn a_session_root_that_cannot_be_created_fails_creation_with_that_error() {
    let temp = TempDir::new();
    let error = create_under_faults(
        &temp,
        vec![
            Rule::new(
                FileOp::CreateDirectory,
                Trigger::Always,
                Fault::Before(FaultError::Os(libc::EIO)),
            )
            .filter(Filter::NameSuffix("fault-root")),
        ],
    )
    .expect_err("EIO creating the root fails creation");
    assert!(error.to_string().contains("os error 5"), "{error}");
    assert!(!temp.join("fault-root").exists());
}

/// A writer ownership that answers `check` with `failure`, when set, and
/// counts `release` calls.
#[derive(Debug, Default)]
struct RecordingOwnership {
    failure: Mutex<Option<String>>,
    releases: AtomicUsize,
}

impl crate::WriterOwnership for RecordingOwnership {
    fn check(&self) -> Result<(), String> {
        match self.failure.lock().unwrap().clone() {
            Some(text) => Err(text),
            None => Ok(()),
        }
    }
    fn release(&self) -> Result<(), String> {
        self.releases.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn a_store_with_a_lease_check_refuses_writes_once_the_check_fails_and_never_releases_it() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let ownership = Arc::new(RecordingOwnership::default());
    store.set_lease_check(Arc::clone(&ownership) as Arc<dyn crate::WriterOwnership>);
    store.append_message(&user("while held")).unwrap();
    *ownership.failure.lock().unwrap() = Some("parent writer lost".into());
    let error = store.append_message(&user("after loss")).unwrap_err();
    assert!(error.to_string().contains("parent writer lost"), "{error}");
    assert_eq!(store.messages().len(), 1);
    // The checked ownership belongs to the parent: dropping the store
    // without closing it does not release it.
    drop(store);
    assert_eq!(ownership.releases.load(Ordering::SeqCst), 0);
}

#[test]
fn dropping_an_unclosed_lease_owning_store_releases_its_lease() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    store.append_message(&user("leased")).unwrap();
    let path = store.path();
    store.close().unwrap();
    let prepared = Prepared::prepare(Path::new(&path), Some(6)).expect("prepare");
    let (store, _) = prepared.activate().expect("activate");
    let lease_dir = Path::new(&path).with_extension("lease");
    assert_eq!(read_lease_heartbeat(&lease_dir)["released"], false);
    drop(store);
    assert_eq!(read_lease_heartbeat(&lease_dir)["released"], true);
}

#[test]
fn the_store_debug_text_names_its_driver_and_keeper_without_their_contents() {
    let temp = TempDir::new();
    let (store, _) = new_store(&temp);
    let text = format!("{store:?}");
    assert!(text.contains("file_driver: FileDriver"), "{text}");
    assert!(text.contains("keeper: LeaseKeeper"), "{text}");
}

#[test]
fn a_session_id_is_exactly_32_lowercase_hexadecimal_characters() {
    assert!(crate::is_session_id("0123456789abcdef0123456789abcdef"));
    assert!(!crate::is_session_id("abc"));
    assert!(!crate::is_session_id("0123456789abcdef0123456789abcdeg"));
    assert!(!crate::is_session_id("0123456789ABCDEF0123456789ABCDEF"));
    assert!(!crate::is_session_id("0123456789abcdef0123456789abcdef0"));
}

#[test]
fn the_transcript_path_of_a_stem_appends_the_suffix() {
    let stem = Path::new("/sessions/key/0123456789abcdef0123456789abcdef");
    assert_eq!(
        crate::transcript_path_for_stem(stem, crate::PLAINTEXT_TRANSCRIPT_SUFFIX),
        PathBuf::from("/sessions/key/0123456789abcdef0123456789abcdef.jsonl")
    );
    assert_eq!(
        crate::transcript_path_for_stem(stem, crate::PASSPHRASE_TRANSCRIPT_SUFFIX),
        PathBuf::from("/sessions/key/0123456789abcdef0123456789abcdef.jsonl.ottoenc")
    );
}
