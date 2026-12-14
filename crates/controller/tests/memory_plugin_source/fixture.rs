//! A trusted shell-script package whose `memory` command logs each request and
//! answers with reply files that the test serializes from `otto_core::memory`.

use otto_controller::fixtures::runtime_session::Options;
use otto_core::memory::*;
use serde_json::{Value, json};
use std::path::PathBuf;

pub const RECALL_MARKER: &str = "plugin-recall-marker-7f3a";
pub const PACKAGE: &str = "memfix";

pub struct Fixture {
    pub root: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Installed package snapshots are read-only; the temporary directory
        // cannot remove them otherwise.
        let _ = std::process::Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(self.root.path())
            .status();
    }
}

fn capability(operation: Operation, effects: Vec<Effect>) -> Capability {
    let mut capability = Capability::new(operation);
    capability.effects = effects;
    capability.supports_delegated_learning = !capability.effects.is_empty();
    capability
}

/// How the fixture package handles `lifecycle` and whether `recall` returns a
/// referenced record (`REFERENCED_ID`).
#[derive(Clone, Default)]
pub struct Lifecycle {
    /// The recalled record carries a reference, so Otto tracks it.
    pub referenced: bool,
    /// The description declares the `lifecycle` operation.
    pub declared: bool,
    /// The state the `lifecycle` reply reports for `REFERENCED_ID` from the start.
    pub state: Option<LifecycleState>,
    pub replacement_id: Option<String>,
}

pub const REFERENCED_ID: &str = "rec-1";

fn description(lifecycle: &Lifecycle) -> ServiceDescription {
    let mut description = ServiceDescription::new("plugin-fixture".into());
    let mut forget = capability(Operation::Forget, vec![Effect::ChangeMemory]);
    forget.forget_targets = vec![ForgetTargetKind::Item];
    forget.forget_levels = vec![ForgetLevel::Suppress];
    description.capabilities = vec![
        capability(Operation::Recall, vec![]),
        capability(Operation::Inspect, vec![]),
        capability(Operation::Remember, vec![Effect::ChangeMemory]),
        forget,
        capability(Operation::Observe, vec![Effect::ChangeMemory]),
    ];
    if lifecycle.declared {
        description
            .capabilities
            .push(capability(Operation::Lifecycle, vec![]));
    }
    description
}

fn receipt() -> Receipt {
    Receipt {
        request_id: "__REQUEST_ID__".into(),
        admission: Admission::Acknowledged,
        completion: Completion::Complete,
        visibility: Visibility::Unknown,
        items: vec![ItemOutcome {
            reference: None,
            state: ItemState::Applied,
            reason: None,
        }],
        forget_coverage: None,
    }
}

fn recall_result(referenced: bool) -> RecallResult {
    RecallResult {
        items: vec![RecallItem {
            // The shell command replaces the scope placeholders with the
            // first scope of the request.
            reference: referenced.then(|| MemoryRef {
                service: "plugin-fixture".into(),
                scope: Scope {
                    namespace: "__SCOPE_NS__".into(),
                    id: "__SCOPE_ID__".into(),
                },
                id: REFERENCED_ID.into(),
                revision: Some("1".into()),
            }),
            content: Content::Text(RECALL_MARKER.into()),
            sources: vec![],
            effective_at: None,
            metadata: Default::default(),
        }],
        used_tokens: Some(8),
        coverage: Coverage::Complete,
    }
}

impl Fixture {
    pub fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }
    pub fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }
    pub fn workspace(&self) -> PathBuf {
        self.root.path().join("workspace")
    }
    pub fn log(&self) -> PathBuf {
        self.root.path().join("memory.log")
    }
    /// The directory the host creates for a plugin source; the old file store's location.
    pub fn file_store(&self) -> PathBuf {
        self.home().join(".otto/memory")
    }
    /// Otto never reads or writes the old built-in store. The host creates
    /// `~/.otto/memory` for a plugin source, so the directory may exist, but
    /// it must hold no entry: this fixture's plugin writes nothing there.
    pub fn assert_file_store_untouched(&self) {
        let store = self.file_store();
        if !store.exists() {
            return;
        }
        let entries: Vec<_> = std::fs::read_dir(&store)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(
            entries.is_empty(),
            "unexpected entries in {store:?}: {entries:?}"
        );
    }
    /// Installs package `PACKAGE`; `recall_exits` makes the command fail for `recall`.
    pub fn install(&self, trust: bool, recall_exits: bool) {
        self.install_with(trust, recall_exits, &Lifecycle::default());
    }
    /// Like `install`, with `lifecycle` choosing the recalled reference and the
    /// `lifecycle` operation. A `state` is answered even when `declared` is
    /// false, so a call to an undeclared operation would be visible.
    pub fn install_with(&self, trust: bool, recall_exits: bool, lifecycle: &Lifecycle) {
        let replies = self.root.path().join("replies");
        std::fs::create_dir_all(&replies).unwrap();
        let write = |name: &str, value: Value| {
            std::fs::write(replies.join(format!("{name}.json")), value.to_string()).unwrap()
        };
        write("describe", json!({"result": description(lifecycle)}));
        if let Some(state) = lifecycle.state {
            self.set_lifecycle(state, lifecycle.replacement_id.clone());
        }
        write("remember", json!({"result": receipt()}));
        write("forget", json!({"result": receipt()}));
        write("observe", json!({"result": receipt()}));
        if !recall_exits {
            write(
                "recall",
                json!({"result": recall_result(lifecycle.referenced)}),
            );
        }
        // Match operation independently of JSON member order; missing replies fail.
        // The request JSON has sorted keys: `"scopes":[{"id":...,"namespace":...`.
        let body = format!(
            "read -r line; printf '%s\\n' \"$line\" >> {log}\n\
             op=$(printf '%s' \"$line\" | sed -n 's/.*\"operation\":\"\\([a-z_]*\\)\".*/\\1/p')\n\
             id=$(printf '%s' \"$line\" | sed -n 's/.*\"request_id\":\"\\([^\"]*\\)\".*/\\1/p')\n\
             ns=$(printf '%s' \"$line\" | sed -n 's/.*\"scopes\":\\[{{\"id\":\"[^\"]*\",\"namespace\":\"\\([^\"]*\\)\".*/\\1/p')\n\
             sid=$(printf '%s' \"$line\" | sed -n 's/.*\"scopes\":\\[{{\"id\":\"\\([^\"]*\\)\",\"namespace\".*/\\1/p')\n\
             sed -e \"s/__REQUEST_ID__/$id/\" -e \"s/__SCOPE_NS__/$ns/\" -e \"s/__SCOPE_ID__/$sid/\" {replies}/$op.json",
            log = self.log().display(),
            replies = replies.display()
        );
        let source = self.root.path().join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("plugin.json"),
            json!({
                "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
                "name": PACKAGE,
                "extensions": {"dev.otto": {
                    "version": 1,
                    "memory": {"command": ["/bin/sh", "-c", body], "timeout": "10s"}
                }}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(self.home()).unwrap();
        let service = otto_plugin::Service::new(&self.home());
        service.install(source.to_str().unwrap(), None).unwrap();
        if trust {
            service.change(PACKAGE, "trust").unwrap();
        }
    }
    /// Replaces the `lifecycle` reply: `REFERENCED_ID` is now in `state`.
    pub fn set_lifecycle(&self, state: LifecycleState, replacement_id: Option<String>) {
        let replies = self.root.path().join("replies");
        std::fs::create_dir_all(&replies).unwrap();
        let reply = json!({"result": LifecycleResult {
            items: vec![LifecycleItem {
                id: REFERENCED_ID.into(),
                state,
                revision: None,
                replacement_id,
            }],
        }});
        std::fs::write(replies.join("lifecycle.json"), reply.to_string()).unwrap();
    }
    /// The requests the memory command received, in order.
    pub fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    pub fn operations(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|request| request["operation"].as_str().unwrap().to_string())
            .collect()
    }
    /// Options over `home/.config/otto/config.toml` with `memory` appended.
    pub fn options(&self, url: &str, memory: &str) -> Options {
        self.options_with_driver(url, memory, "off")
    }
    /// Like `options`, with `[sandbox] driver` set to `driver`.
    pub fn options_with_driver(&self, url: &str, memory: &str, driver: &str) -> Options {
        let home = self.home();
        let workspace = self.workspace();
        std::fs::create_dir_all(home.join(".config/otto")).unwrap();
        // The Seatbelt driver keeps its private state under `$HOME/Library/Caches`,
        // which every macOS user account already has.
        std::fs::create_dir_all(home.join("Library/Caches")).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let origin = url::Url::parse(url).unwrap().origin().ascii_serialization();
        std::fs::write(
            home.join(".config/otto/config.toml"),
            format!(
                "default_model = \"test/offline-test\"\n[providers.test]\ntype = \
                \"openai-compatible\"\nbase_url = \"{url}\"\n\
                api_key_env = \"TEST_KEY\"\ntrusted_origins = [\"{origin}\"]\n\
                allow_http_origins = [\"{origin}\"]\n[providers.test.models.offline-test]\n[sandbox]\ndriver = \
                \"{driver}\"\n[agents]\nenabled = false\n[server]\nworkspace_roots = [\"{}\"]\n{memory}\n",
                self.root.path().to_string_lossy()
            ),
        )
        .unwrap();
        Options {
            workspace,
            environment: vec![
                ("HOME".to_string(), home.to_string_lossy().into_owned()),
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("TEST_KEY".to_string(), "offline-placeholder".to_string()),
            ],
            memory_injection: None,
        }
    }
}

pub fn plugin_memory_config() -> String {
    format!("[memory]\nbackend = \"plugin:{PACKAGE}\"")
}
