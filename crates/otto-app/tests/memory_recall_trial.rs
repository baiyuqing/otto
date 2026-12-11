//! Standalone coverage with isolated, synthetic homes and stores.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;

use otto_core::config::memory::MemoryRuntime;
use otto_runtime::fixtures::plugin_package::Fixture;
use otto_runtime::memory::{RememberRequest, Scope};
use serde_json::{Value, json};

fn otto(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_otto"))
        .env_clear()
        .env("HOME", home)
        .current_dir(home)
        .args(args)
        .output()
        .expect("run otto")
}

fn trial(home: &Path) -> Output {
    otto(home, &["memory", "recall-trial"])
}

fn write_config(home: &Path, text: &str) {
    let dir = home.join(".config/otto");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.toml"), text).unwrap();
}

fn assert_refusal(output: Output, message: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        format!("otto: memory recall-trial: {message}\n").into_bytes()
    );
}

#[test]
fn discoverable_and_argument_free() {
    let home = tempfile::tempdir().unwrap();
    let help = otto(home.path(), &["--help"]);
    assert!(help.status.success());
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .lines()
            .any(|line| line.trim() == "otto memory recall-trial")
    );
    let usage = otto(home.path(), &["memory"]);
    assert!(
        String::from_utf8(usage.stderr)
            .unwrap()
            .contains("otto memory recall-trial")
    );
    let extra = otto(
        home.path(),
        &["memory", "recall-trial", "synthetic-extra-argument"],
    );
    assert_eq!(extra.status.code(), Some(2));
    assert!(extra.stdout.is_empty());
    assert_eq!(extra.stderr, b"usage: otto memory recall-trial\n");
    assert!(tree(home.path()).is_empty());
}

#[test]
fn missing_store_is_not_initialized() {
    let home = tempfile::tempdir().unwrap();
    assert_refusal(trial(home.path()), "built-in memory store is unavailable");
    assert!(tree(home.path()).is_empty());
}

#[test]
fn fails_closed_on_unavailable_or_invalid_configuration() {
    let home = tempfile::tempdir().unwrap();
    let config_path = home.path().join(".config/otto/config.toml");
    fs::create_dir_all(&config_path).unwrap();
    let before = tree(home.path());
    assert_refusal(
        trial(home.path()),
        "configuration is invalid or unavailable",
    );
    assert_eq!(tree(home.path()), before);

    fs::remove_dir(&config_path).unwrap();
    std::os::unix::fs::symlink("synthetic-missing-config.toml", &config_path).unwrap();
    assert_refusal(
        trial(home.path()),
        "configuration is invalid or unavailable",
    );
    fs::remove_file(&config_path).unwrap();
    write_config(home.path(), "[memory]\nbackend = 'synthetic-unsupported'\n");
    assert_refusal(
        trial(home.path()),
        "configuration is invalid or unavailable",
    );
    write_config(home.path(), "[memory\ninvalid-synthetic-config");
    assert_refusal(
        trial(home.path()),
        "configuration is invalid or unavailable",
    );
    assert!(!home.path().join(".otto").exists());
}

#[test]
fn refuses_disabled_memory_and_unavailable_required_encryption() {
    let home = tempfile::tempdir().unwrap();
    write_config(home.path(), "[memory]\nenabled = false\n");
    assert_refusal(trial(home.path()), "memory is disabled");
    write_config(home.path(), "[memory]\nrequire_encryption = true\n");
    assert_refusal(trial(home.path()), "built-in memory store is unavailable");
    assert!(!home.path().join(".otto").exists());
}

#[test]
fn does_not_invoke_trusted_memory_plugin() {
    // The installer canonicalizes its source. Keep this fixture in the visible
    // checkout so it runs under the macOS sandbox's private temp directory too.
    let fixture = Fixture {
        home: tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap(),
    };
    let home = fixture.home.path();
    let marker = home.join("plugin-invoked");
    let package = fixture.package_with_extension(
        "synthetic-backend",
        json!({"version": 1, "memory": {"command": ["/usr/bin/touch", marker], "timeout": "1s"}}),
    );
    fixture.install(&package);
    fixture
        .service()
        .change("synthetic-backend", "trust")
        .unwrap();
    write_config(home, "[memory]\nbackend = 'plugin:synthetic-backend'\n");
    let before = tree(home);
    assert_refusal(trial(home), "plugin backends are not supported");
    assert!(!marker.exists());
    assert_eq!(tree(home), before);
}

#[test]
fn populated_store_uses_user_config_and_prints_only_anonymous_aggregates() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    write_config(
        home,
        "[memory]\nbackend = 'sqlite'\nmax_results = 3\nrecall_tokens = 128\n",
    );
    let store = home.join(".otto/memory");
    let runtime = MemoryRuntime {
        enabled: true,
        backend: "files".into(),
        dir: store.to_string_lossy().into_owned(),
        required: true,
        ..MemoryRuntime::default()
    };
    let (service, _, usable) =
        otto_runtime::runtime::wiring::open_memory_service(&runtime, &[], &mut Vec::new()).unwrap();
    assert!(usable);
    let mut ids = Vec::new();
    for (key, text) in [
        (
            "synthetic-private-key-a",
            "Synthetic body about violet graph layouts.",
        ),
        (
            "synthetic-private-key-b",
            "Synthetic text about ochre test patterns.",
        ),
    ] {
        let record = service
            .remember(&RememberRequest {
                scope: Scope::new("workspace", "synthetic-private-workspace"),
                kind: "note".into(),
                key: key.into(),
                text: text.into(),
                ..RememberRequest::default()
            })
            .unwrap();
        ids.push(record.id);
    }
    service.close().unwrap();
    // Neither project configuration nor its plugin/commands are relevant.
    fs::write(
        home.join(".otto/config.toml"),
        "[invalid synthetic project config",
    )
    .unwrap();
    let before = tree(home);
    let output = trial(home);
    assert!(
        output.status.success(),
        "unexpected stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let json_text = String::from_utf8(output.stdout).unwrap();
    let report: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(report["limits"]["max_results"], 3);
    assert_eq!(report["limits"]["recall_tokens"], 128);
    assert_eq!(report["workspaces"].as_array().unwrap().len(), 1);
    for private in [
        "synthetic-private",
        "violet",
        "ochre",
        home.to_str().unwrap(),
    ]
    .into_iter()
    .chain(ids.iter().map(String::as_str))
    {
        assert!(!json_text.contains(private));
    }
    assert_eq!(tree(home), before);
}

#[test]
fn does_not_reconcile_stale_evidence_or_create_a_missing_lock() {
    use otto_runtime::memory::evidence::{Evidence, EvidenceProvenance, bind};

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let store = home.join(".otto/memory");
    let runtime = MemoryRuntime {
        enabled: true,
        backend: "files".into(),
        dir: store.to_string_lossy().into_owned(),
        required: true,
        ..MemoryRuntime::default()
    };
    let (service, _, usable) =
        otto_runtime::runtime::wiring::open_memory_service(&runtime, &[], &mut Vec::new()).unwrap();
    assert!(usable);
    let scope = Scope::new("workspace", "synthetic-evidence-scope");
    let source = service
        .remember(&RememberRequest {
            scope: scope.clone(),
            kind: "note".into(),
            text: "Synthetic source record for a bluebird observation.".into(),
            ..RememberRequest::default()
        })
        .unwrap();
    let mut dependent = RememberRequest {
        scope,
        kind: "note".into(),
        text: "Synthetic dependent record about a bluebird observation.".into(),
        ..RememberRequest::default()
    };
    bind(
        &mut dependent.metadata,
        &[Evidence::Record {
            id: source.id.clone(),
            revision: source.revision,
            provenance: EvidenceProvenance::User,
        }],
        "synthetic validity note",
        false,
    )
    .unwrap();
    service.remember(&dependent).unwrap();
    service.close().unwrap();

    // Simulate a crash between a source revision change and reconciliation.
    let path = store.join("records").join(format!("{}.md", source.id));
    let previous = fs::read_to_string(&path).unwrap();
    let newer = previous.replacen(
        &format!("\nrevision: {}\n", source.revision),
        &format!("\nrevision: {}\n", source.revision + 1),
        1,
    );
    assert_ne!(newer, previous);
    fs::write(path, newer).unwrap();
    let before = tree(home);
    assert_stale_evidence_report(trial(home));
    assert_eq!(tree(home), before);

    let lock = store.join(".lock");
    fs::remove_file(&lock).unwrap();
    let before = tree(home);
    assert_stale_evidence_report(trial(home));
    assert!(!lock.exists());
    assert_eq!(tree(home), before);

    fs::write(store.join("identity.json"), "synthetic-invalid-identity").unwrap();
    let before = tree(home);
    assert_refusal(trial(home), "built-in memory store is unavailable");
    assert!(!lock.exists());
    assert_eq!(tree(home), before);
}

fn assert_stale_evidence_report(output: Output) {
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["workspaces"][0]["evidence_invalidated_records"], 1);
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    path: PathBuf,
    kind: fs::FileType,
    changed: (i64, i64),
    modified: SystemTime,
    mode: u32,
    content: Option<Vec<u8>>,
}

// Exclude access time: reading the synthetic files is allowed. Check the whole
// home, so an unrelated startup side effect is also caught.
fn tree(root: &Path) -> Vec<Entry> {
    fn walk(root: &Path, dir: &Path, entries: &mut Vec<Entry>) {
        for child in fs::read_dir(dir).unwrap() {
            let path = child.unwrap().path();
            let info = fs::symlink_metadata(&path).unwrap();
            entries.push(Entry {
                path: path.strip_prefix(root).unwrap().to_owned(),
                kind: info.file_type(),
                changed: (info.ctime(), info.ctime_nsec()),
                modified: info.modified().unwrap(),
                mode: info.mode(),
                content: info.is_file().then(|| fs::read(&path).unwrap()),
            });
            if info.is_dir() {
                walk(root, &path, entries);
            }
        }
    }
    let mut entries = Vec::new();
    walk(root, root, &mut entries);
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}
