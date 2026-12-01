//! The durable [`Mailbox`](otto_core::mailbox::Mailbox) adapter: an
//! in-memory [`Inbox`] whose every change is mirrored to a JSON sidecar file
//! beside a session or child transcript.
//!
//! `install` gives the inbox an input-id source and a persistence hook;
//! `load` restores a sidecar before the inbox is shared with any producer.
//! Writes use `remind::replace_private_with` (temporary file, `fsync`, rename,
//! directory `fsync`) and report failures to the enqueueing caller instead of
//! dropping them. The sidecar is the pending queue; the session file is the
//! delivery record, which [`Session::append_input_if_absent`] consults so an
//! entry appended before an interruption is not delivered twice.
//!
//! [`Session::append_input_if_absent`]: otto_core::session::Session::append_input_if_absent

use std::io::Read;
use std::path::{Path, PathBuf};

use otto_core::agent::inbox::{Entry, Inbox, MAX_MAILBOX_TOTAL_BYTES, PersistError};
use sha2::{Digest, Sha256};

use crate::schedule::remind;
use otto_platform::fsops::{PosixPublish, PublishOps};

/// IDs backed by a recoverable intent in this exact session/workspace.
pub(crate) fn recoverable_local_ids(
    session: &crate::runtime::builder::SharedSession,
) -> std::collections::HashSet<String> {
    let header = session.header();
    session
        .handle()
        .input_submission_events()
        .unwrap_or_default()
        .iter()
        .filter_map(|encoded| {
            let value: serde_json::Value = serde_json::from_str(encoded).ok()?;
            if value.get("session")?.as_str()? != header.id
                || value.get("workspace")?.as_str()? != header.workspace
            {
                return None;
            }
            value.get("id")?.as_str().map(str::to_owned)
        })
        .collect()
}

/// Local TUI guidance surviving process loss is recoverable intent, not replay authority.
/// Called only while constructing the mailbox, before producers receive it. The
/// append-only session submission record retains its text and stable ID.
pub(crate) fn hold_local_input_recovery(
    journal: &dyn otto_core::mailbox::Mailbox,
    recoverable_ids: &std::collections::HashSet<String>,
) {
    use otto_core::model::{InputSource, InputTransport};
    let entries = journal
        .queued()
        .into_iter()
        .filter(|entry| {
            !(recoverable_ids.contains(&entry.notification.id)
                && entry.notification.input_provenance.is_some_and(|origin| {
                    origin.source == InputSource::Tui && origin.transport == InputTransport::Local
                }))
        })
        .collect();
    let _ = journal.load(entries);
}

/// A fresh input id for a notification enqueued without one: `in_` followed
/// by 32 random hex digits, or empty when randomness is unavailable (the
/// notification is then delivered at least once).
pub fn new_input_id() -> String {
    otto_platform::random::random_id()
        .map(|random| format!("in_{random}"))
        .unwrap_or_default()
}

/// Makes `inbox` durable: notifications enqueued without an id get one, and
/// every change is written to the path `sidecar` returns at that moment.
/// A missing path or owning transcript is a definite pre-commit failure.
/// `suffix` is the sidecar's file-name suffix (`.inbox.json`), used to find
/// the owning transcript and reject writes after it is archived.
pub(crate) fn install(
    inbox: &Inbox,
    suffix: &str,
    sidecar: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
) {
    install_with(inbox, suffix, sidecar, true);
}

/// Installs the session notification sidecar before a lazy session has a path.
/// Until the transcript's first write supplies one, notifications remain
/// explicitly process-local; the next mutation mirrors the complete queue.
pub(crate) fn install_lazy(
    inbox: &Inbox,
    suffix: &str,
    sidecar: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
) {
    install_with(inbox, suffix, sidecar, false);
}

fn install_with(
    inbox: &Inbox,
    suffix: &str,
    sidecar: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
    require_path: bool,
) {
    let suffix = suffix.to_owned();
    inbox.set_id_source(Box::new(new_input_id));
    inbox.set_persist(Box::new(move |entries| match sidecar() {
        Some(path) => write(&path, &suffix, entries),
        None if !require_path => Ok(()),
        None => Err(PersistError::before(
            "the owning session has no durable mailbox path",
        )),
    }));
}

/// Restores the sidecar at `path` into `inbox`. A missing file loads an
/// empty queue. An unreadable or malformed file is moved aside to
/// `<path>.corrupt-<unix seconds>` and returned as a warning, rather than
/// silently dropping what it held. Entries written before input ids existed
/// get a fresh id, so they are delivered at least once and exactly once
/// afterwards.
pub(crate) fn load(inbox: &Inbox, path: &Path) -> Option<String> {
    const JSON_OVERHEAD_BYTES: u64 = 8 * 1024 * 1024;
    let maximum = MAX_MAILBOX_TOTAL_BYTES as u64 + JSON_OVERHEAD_BYTES;
    let raw = match read_bounded(path, maximum) {
        Ok(raw) => raw,
        Err(SidecarReadError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            inbox.load(Vec::new()).expect("an empty mailbox is valid");
            return None;
        }
        Err(SidecarReadError::TooLarge) => {
            inbox.load(Vec::new()).expect("an empty mailbox is valid");
            return Some(set_aside(
                path,
                &format!("mailbox sidecar exceeds {maximum} bytes"),
            ));
        }
        Err(SidecarReadError::Io(error)) => {
            inbox.load(Vec::new()).expect("an empty mailbox is valid");
            return Some(set_aside(path, &error.to_string()));
        }
    };
    match serde_json::from_str::<Vec<Entry>>(&raw) {
        Ok(mut entries) => {
            let mut migrated = false;
            for entry in &mut entries {
                if entry.notification.id.is_empty() {
                    entry.notification.id = legacy_input_id(path, entry);
                    migrated = true;
                }
            }
            if let Err(error) = inbox.load(entries.clone()) {
                inbox.load(Vec::new()).expect("an empty mailbox is valid");
                return Some(set_aside(path, &error.to_string()));
            }
            if migrated && let Err(error) = write(path, sidecar_suffix(path), &entries) {
                return Some(format!(
                    "pending inputs in {} were assigned stable legacy ids but the migrated sidecar could not be saved: {error}",
                    path.display()
                ));
            }
            None
        }
        Err(error) => {
            inbox.load(Vec::new()).expect("an empty mailbox is valid");
            Some(set_aside(path, &error.to_string()))
        }
    }
}

enum SidecarReadError {
    Io(std::io::Error),
    TooLarge,
}

fn read_bounded(path: &Path, maximum: u64) -> Result<String, SidecarReadError> {
    let (directory, name) =
        otto_platform::fsops::open_parent(path).map_err(SidecarReadError::Io)?;
    let file = otto_platform::fsops::posix::open_at_no_follow(&directory, name, libc::O_RDONLY)
        .map_err(SidecarReadError::Io)?;
    if file.metadata().map_err(SidecarReadError::Io)?.len() > maximum {
        return Err(SidecarReadError::TooLarge);
    }
    let mut raw = String::new();
    file.take(maximum + 1)
        .read_to_string(&mut raw)
        .map_err(SidecarReadError::Io)?;
    if raw.len() as u64 > maximum {
        return Err(SidecarReadError::TooLarge);
    }
    Ok(raw)
}

fn legacy_input_id(path: &Path, entry: &Entry) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"otto-mailbox-legacy-id-v1\0");
    if let Some(name) = path.file_name() {
        hasher.update(name.to_string_lossy().as_bytes());
    }
    hasher.update(entry.seq.to_le_bytes());
    if let Ok(encoded) = serde_json::to_vec(&entry.notification) {
        hasher.update(encoded);
    }
    let digest = hasher.finalize();
    let mut encoded = String::with_capacity(digest.len() * 2);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in digest {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    format!("in_legacy_{encoded}")
}

fn sidecar_suffix(path: &Path) -> &str {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    for suffix in [
        ".inbox.json",
        ".inputs.json",
        ".followups.json",
        ".turns.json",
    ] {
        if name.ends_with(suffix) {
            return suffix;
        }
    }
    ".inbox.json"
}

fn set_aside(path: &Path, reason: &str) -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(".corrupt-{seconds}"));
    let aside = PathBuf::from(aside);
    match std::fs::rename(path, &aside) {
        Ok(()) => match otto_platform::fsops::open_parent(&aside)
            .and_then(|(directory, name)| PosixPublish.sync_dir(&directory, name))
        {
            Ok(()) => format!(
                "pending inputs in {} could not be read ({reason}); moved to {}",
                path.display(),
                aside.display()
            ),
            Err(error) => format!(
                "pending inputs in {} could not be read ({reason}); moved to {}, but the directory sync failed: {error}",
                path.display(),
                aside.display()
            ),
        },
        Err(error) => format!(
            "pending inputs in {} could not be read ({reason}) or moved aside: {error}",
            path.display()
        ),
    }
}

/// Mirrors `entries` to `path`, removing the file once the queue is empty.
/// Skips the write once the owning transcript is gone
/// ([`remind::session_file_exists`]): a notification pushed after the
/// session is archived must not recreate the sidecar the archive removed.
pub(crate) fn write(path: &Path, suffix: &str, entries: &[Entry]) -> Result<(), PersistError> {
    write_with(path, suffix, entries, &PosixPublish)
}

fn write_with(
    path: &Path,
    suffix: &str,
    entries: &[Entry],
    publish: &dyn PublishOps,
) -> Result<(), PersistError> {
    if entries.is_empty() {
        return remind::remove_private_mailbox_with(path, publish);
    }
    if !remind::session_file_exists(path, suffix) {
        return Err(PersistError::before(format!(
            "owning session for {} is unavailable",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            PersistError::before(format!("create {}: {error}", parent.display()))
        })?;
    }
    let redactor = otto_core::agent::redactor::Redactor::new(&[]);
    let mut recorded = entries.to_vec();
    for entry in &mut recorded {
        entry.notification.text = redactor.redact_record_text(&entry.notification.text);
    }
    let body = serde_json::to_vec_pretty(&recorded)
        .map_err(|error| PersistError::before(format!("encode pending inputs: {error}")))?;
    remind::replace_private_mailbox_with(path, &body, publish)
}

#[cfg(test)]
mod tests {
    use otto_core::agent::inbox::Notification;

    use super::*;
    use otto_faults::publish::FaultyPublishOps;
    use otto_faults::{Fault, FaultError, FaultPlan, Rule, Trigger};
    use otto_platform::fsops::PublishStep;

    fn session_dir() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("s1.jsonl"), "").expect("session file");
        let path = dir.path().join("s1.inbox.json");
        (dir, path)
    }

    #[test]
    fn the_sidecar_adapter_keeps_the_mailbox_contract_across_a_reload() {
        let root = tempfile::tempdir().expect("dir");
        let next = std::sync::atomic::AtomicUsize::new(0);
        let last = std::sync::Mutex::new(PathBuf::new());
        let fresh = || -> std::sync::Arc<dyn otto_core::mailbox::Mailbox> {
            let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::fs::write(root.path().join(format!("s{n}.jsonl")), "").expect("session file");
            let path = root.path().join(format!("s{n}.inbox.json"));
            *last.lock().expect("path") = path.clone();
            let inbox = Inbox::new(None);
            install(&inbox, ".inbox.json", move || Some(path.clone()));
            assert_eq!(load(&inbox, &last.lock().expect("path")), None);
            std::sync::Arc::new(inbox)
        };
        let reopen = |old: std::sync::Arc<dyn otto_core::mailbox::Mailbox>| {
            drop(old);
            let path = last.lock().expect("path").clone();
            let inbox = Inbox::new(None);
            assert_eq!(load(&inbox, &path), None);
            let hook = path.clone();
            install(&inbox, ".inbox.json", move || Some(hook.clone()));
            std::sync::Arc::new(inbox) as std::sync::Arc<dyn otto_core::mailbox::Mailbox>
        };
        otto_core::conformance::mailbox(&fresh, Some(&reopen))
            .unwrap_or_else(|failure| panic!("{failure}"));
    }

    #[test]
    fn enqueued_notifications_get_an_id_and_reach_the_sidecar() {
        let (_dir, path) = session_dir();
        let inbox = Inbox::new(None);
        let hook_path = path.clone();
        install(&inbox, ".inbox.json", move || Some(hook_path.clone()));
        inbox
            .enqueue(Notification {
                text: "hello".into(),
                ..Notification::default()
            })
            .expect("persisted");
        let stored: Vec<Entry> =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("sidecar")).expect("json");
        assert_eq!(stored.len(), 1);
        assert!(stored[0].notification.id.starts_with("in_"));
    }

    #[test]
    fn recording_masks_queued_content_on_disk_but_keeps_the_live_queue() {
        let (_dir, path) = session_dir();
        let inbox = Inbox::new(None);
        let hook_path = path.clone();
        install(&inbox, ".inbox.json", move || Some(hook_path.clone()));
        let candidate = "opaque-value-123";
        let text = format!(r#"{{"text":"client_secret={candidate}","channel":"telegram"}}"#);
        inbox
            .enqueue(Notification {
                id: "queued-1".into(),
                text: text.clone(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(inbox.queued()[0].notification.text, text);
        assert!(!std::fs::read_to_string(&path).unwrap().contains(candidate));
        let restored = Inbox::new(None);
        assert_eq!(load(&restored, &path), None);
        assert_eq!(restored.queued()[0].notification.id, "queued-1");
        assert!(!restored.queued()[0].notification.text.contains(candidate));
        let saved: serde_json::Value =
            serde_json::from_str(&restored.queued()[0].notification.text).unwrap();
        assert_eq!(saved["channel"], "telegram");
    }

    /// Two notifications are enqueued through a sidecar whose publish ends
    /// the process at the second save's `step`.
    fn crash_on_second_save(dir: &Path, step: PublishStep) {
        let plan = FaultPlan::new(vec![Rule::new(step, Trigger::Nth(2), Fault::Exit)]);
        let publish = FaultyPublishOps::new(plan);
        std::fs::write(dir.join("s1.jsonl"), "").expect("session file");
        let path = dir.join("s1.inbox.json");
        let inbox = Inbox::new(None);
        inbox.set_id_source(Box::new(new_input_id));
        inbox.set_persist(Box::new(move |entries| {
            write_with(&path, ".inbox.json", entries, &publish)
        }));
        for text in ["previous", "prompt"] {
            let _ = inbox.enqueue(Notification {
                text: text.into(),
                ..Notification::default()
            });
        }
    }

    fn reloaded_texts(dir: &Path) -> Vec<String> {
        let inbox = Inbox::new(None);
        assert_eq!(load(&inbox, &dir.join("s1.inbox.json")), None);
        inbox
            .queued()
            .into_iter()
            .map(|entry| entry.notification.text)
            .collect()
    }

    #[test]
    fn a_crash_before_the_sidecar_rename_reloads_the_previous_queue() {
        use otto_faults::crash::{self, CRASH_EXIT, Role};
        crash::run(crash::name_of(&|| {}), |role| match role {
            Role::Child(dir) => crash_on_second_save(dir, PublishStep::Rename),
            Role::Parent(dir, status) => {
                assert_eq!(
                    status.code(),
                    Some(CRASH_EXIT),
                    "child did not crash at the fault"
                );
                assert_eq!(reloaded_texts(dir), ["previous"]);
            }
        });
    }

    #[test]
    fn a_crash_before_the_sidecar_directory_sync_reloads_the_previous_queue_and_the_prompt() {
        use otto_faults::crash::{self, CRASH_EXIT, Role};
        crash::run(crash::name_of(&|| {}), |role| match role {
            Role::Child(dir) => crash_on_second_save(dir, PublishStep::DirSync),
            Role::Parent(dir, status) => {
                assert_eq!(
                    status.code(),
                    Some(CRASH_EXIT),
                    "child did not crash at the fault"
                );
                assert_eq!(reloaded_texts(dir), ["previous", "prompt"]);
            }
        });
    }

    #[test]
    fn a_precommit_write_failure_is_reported_and_the_entry_is_not_visible() {
        let (dir, _path) = session_dir();
        // A directory where the sidecar file should be makes the rename fail.
        let blocked = dir.path().join("s1.inbox.json");
        std::fs::create_dir(&blocked).expect("block");
        std::fs::write(blocked.join("x"), "").expect("non-empty dir");
        let inbox = Inbox::new(None);
        install(&inbox, ".inbox.json", move || Some(blocked.clone()));
        let error = inbox
            .enqueue(Notification {
                text: "hello".into(),
                ..Notification::default()
            })
            .expect_err("not persisted");
        assert!(error.definitely_not_committed(), "{error}");
        assert!(inbox.is_empty());
    }

    #[test]
    fn a_directory_sync_failure_reports_commit_unknown_and_keeps_the_entry_visible() {
        let (_dir, path) = session_dir();
        let plan = FaultPlan::new(vec![Rule::new(
            PublishStep::DirSync,
            Trigger::Always,
            Fault::Before(FaultError::Kind(std::io::ErrorKind::Other)),
        )]);
        let publish = FaultyPublishOps::new(plan.clone());
        let inbox = Inbox::new(None);
        let hook_path = path.clone();
        inbox.set_id_source(Box::new(new_input_id));
        inbox.set_persist(Box::new(move |entries| {
            write_with(&hook_path, ".inbox.json", entries, &publish)
        }));

        let error = inbox
            .enqueue(Notification {
                text: "hello".into(),
                ..Notification::default()
            })
            .expect_err("directory sync must be uncertain");

        assert!(error.commit_unknown(), "{error}");
        assert_eq!(inbox.len(), 1);
        assert!(
            path.exists(),
            "rename completed before directory sync failed"
        );
        plan.assert_all_fired();
    }

    #[test]
    fn an_uncertain_unlink_keeps_the_entry_until_a_retry_syncs_the_directory() {
        let (_dir, path) = session_dir();
        let plan = FaultPlan::new(vec![Rule::new(
            PublishStep::DirSync,
            Trigger::Nth(2),
            Fault::Before(FaultError::Kind(std::io::ErrorKind::Other)),
        )]);
        let publish = FaultyPublishOps::new(plan.clone());
        let inbox = Inbox::new(None);
        let hook_path = path.clone();
        inbox.set_id_source(Box::new(new_input_id));
        inbox.set_persist(Box::new(move |entries| {
            write_with(&hook_path, ".inbox.json", entries, &publish)
        }));
        let seq = inbox
            .enqueue(Notification {
                text: "hello".into(),
                ..Notification::default()
            })
            .expect("enqueue");

        let error = inbox.remove_seq(seq).expect_err("directory sync must fail");

        assert!(error.commit_unknown(), "{error}");
        assert_eq!(inbox.queued()[0].seq, seq);
        assert!(
            !path.exists(),
            "unlink happened before its lost acknowledgement"
        );
        inbox
            .remove_seq(seq)
            .expect("retry persistence")
            .expect("entry remains queued");
        assert!(inbox.is_empty());
        plan.assert_all_fired();
    }

    #[test]
    fn an_oversized_sidecar_is_moved_aside_without_being_read() {
        let (_dir, path) = session_dir();
        let file = std::fs::File::create(&path).expect("sidecar");
        file.set_len(MAX_MAILBOX_TOTAL_BYTES as u64 + 8 * 1024 * 1024 + 1)
            .expect("sparse sidecar");
        let inbox = Inbox::new(None);

        let warning = load(&inbox, &path).expect("warning");

        assert!(warning.contains("exceeds"), "{warning}");
        assert!(inbox.is_empty());
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_sidecar_symlink_is_quarantined_without_reading_its_target() {
        let (dir, path) = session_dir();
        let target = dir.path().join("outside.json");
        std::fs::write(&target, r#"[{"seq":0,"text":"secret"}]"#).expect("target");
        std::os::unix::fs::symlink(&target, &path).expect("sidecar symlink");
        let inbox = Inbox::new(None);

        let warning = load(&inbox, &path).expect("warning");

        assert!(warning.contains("moved to"), "{warning}");
        assert!(inbox.is_empty());
        assert_eq!(
            std::fs::read_to_string(&target).expect("target remains"),
            r#"[{"seq":0,"text":"secret"}]"#
        );
    }

    #[test]
    fn a_corrupt_sidecar_is_moved_aside_with_a_warning() {
        let (dir, path) = session_dir();
        std::fs::write(&path, "{not json").expect("corrupt");
        let inbox = Inbox::new(None);
        let warning = load(&inbox, &path).expect("warning");
        assert!(warning.contains("moved to"), "{warning}");
        assert!(inbox.is_empty());
        assert!(!path.exists());
        let aside = std::fs::read_dir(dir.path())
            .expect("dir")
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(aside);
    }

    #[test]
    fn semantically_invalid_sidecars_are_moved_aside() {
        let (dir, path) = session_dir();
        std::fs::write(
            &path,
            r#"[{"seq":1,"task_id":"","kind":null,"text":"a","usage":null,"id":"same"},{"seq":2,"task_id":"","kind":null,"text":"b","usage":null,"id":"same"}]"#,
        )
        .expect("invalid sidecar");
        let inbox = Inbox::new(None);
        let warning = load(&inbox, &path).expect("warning");
        assert!(warning.contains("duplicate input id"), "{warning}");
        assert!(inbox.is_empty());
        assert!(!path.exists());
        assert!(
            std::fs::read_dir(dir.path())
                .expect("dir")
                .filter_map(Result::ok)
                .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
        );
    }

    #[test]
    fn legacy_entries_without_an_id_get_one_on_load() {
        let (_dir, path) = session_dir();
        std::fs::write(
            &path,
            r#"[{"seq":3,"task_id":"t1","kind":"task_finished","text":"done","usage":null}]"#,
        )
        .expect("legacy sidecar");
        let inbox = Inbox::new(None);
        assert_eq!(load(&inbox, &path), None);
        let queued = inbox.queued();
        assert_eq!(queued[0].seq, 3);
        assert!(queued[0].notification.id.starts_with("in_legacy_"));
        let first = queued[0].notification.id.clone();
        let reopened = Inbox::new(None);
        assert_eq!(load(&reopened, &path), None);
        assert_eq!(reopened.queued()[0].notification.id, first);
    }

    /// Consumers depend on the `Mailbox` port. Only the places that create
    /// the in-memory adapter name `Inbox` outside tests: this composition
    /// layer, the task registry that owns the parent and child queues, and
    /// the runner's fallback for a task it cannot find.
    #[test]
    fn only_composition_code_names_the_concrete_inbox() {
        const ALLOWED: &[&str] = &[
            "runtime/",
            "subagent/tasks.rs",
            "subagent/tasks/recovery.rs",
            "subagent/runner.rs",
            "subagent/runner/child_run.rs",
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("read src").flatten() {
                let path = entry.path();
                let name = path.file_name().unwrap().to_string_lossy();
                // Out-of-line test modules: `tests`, `tests.rs`, `*_tests`, `*_tests.rs`.
                let stem = name.trim_end_matches(".rs");
                if stem == "tests" || stem.ends_with("_tests") {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                    continue;
                }
                let relative = path
                    .strip_prefix(&root)
                    .expect("under src")
                    .to_string_lossy()
                    .replace('\\', "/");
                if ALLOWED.iter().any(|allowed| relative.starts_with(allowed)) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("read source");
                let production = text.split("#[cfg(test)]").next().unwrap_or_default();
                if production
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .any(|line| line.contains("Inbox"))
                {
                    offenders.push(relative);
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "depend on otto_core::mailbox::Mailbox instead of Inbox in {offenders:?}"
        );
    }

    #[test]
    fn restart_holds_local_guidance_but_preserves_http_and_acp_recovery() {
        use otto_core::mailbox::{Inbox, Mailbox, Notification, NotificationKind};
        use otto_core::model::{InputProvenance, InputSource, InputTransport};
        let inbox = Inbox::default();
        for (id, provenance) in [
            ("local", InputProvenance::local(InputSource::Tui)),
            (
                "http",
                InputProvenance::remote(InputTransport::Http, Some(InputSource::Tui)),
            ),
            (
                "acp",
                InputProvenance::remote(InputTransport::Acp, Some(InputSource::Connector)),
            ),
        ] {
            inbox
                .enqueue(Notification {
                    kind: Some(NotificationKind::UserMessage),
                    id: id.into(),
                    scope: "lost-turn".into(),
                    text: "guidance".into(),
                    input_provenance: Some(provenance),
                    ..Default::default()
                })
                .unwrap();
        }
        hold_local_input_recovery(&inbox, &std::collections::HashSet::from(["local".into()]));
        let ids: Vec<_> = Mailbox::queued(&inbox)
            .into_iter()
            .map(|entry| entry.notification.id)
            .collect();
        assert_eq!(ids, vec!["http", "acp"]);
    }
}
