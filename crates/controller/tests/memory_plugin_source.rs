//! A `[memory] backend = "plugin:<package>"` source: the package's memory
//! command replaces the file store. Offline: a scripted provider and a shell
//! script package that logs its requests.
#[path = "memory_plugin_source/fixture.rs"]
mod fixture;

use otto_assembly::fixtures::scripted_provider;
use std::sync::{Arc, atomic::AtomicUsize};

use fixture::{Fixture, RECALL_MARKER, plugin_memory_config};
use otto_agent::Event;
use otto_controller::approval::ApprovalDecision;
use otto_controller::fixtures::runtime_session::{Runtime, Session};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// The config file lock is held per runtime: tests take this lock in turn.
static ONE_OTTO: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Startup composes a large future; give the test its own stack.
fn run<F: std::future::Future<Output = ()> + Send + 'static>(future: F) {
    let _turn = ONE_OTTO
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| tokio::runtime::Runtime::new().unwrap().block_on(future))
        .unwrap()
        .join()
        .unwrap();
}

fn serve(replies: Vec<String>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    scripted_provider::serve(scripted_provider::Script {
        replies,
        served: Arc::new(AtomicUsize::new(0)),
    })
}

/// Runs one turn and returns the events' warning texts.
async fn turn(session: &Session, text: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    session
        .prompt(
            text,
            &mut |event| {
                if let Event::MemoryWarning { message } = event {
                    warnings.push(message);
                }
            },
            &CancellationToken::new(),
            |_| async { ApprovalDecision::Deny },
        )
        .await
        .unwrap();
    warnings
}

fn request_json(bodies: &[String], index: usize) -> Value {
    serde_json::from_str(&bodies[index]).unwrap()
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["function"]["name"].as_str().map(String::from))
        .collect()
}

fn message_text(request: &Value) -> String {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn recall_reaches_the_request_and_the_file_store_stays_closed() {
    run(async {
        let fixture = Fixture::new();
        fixture.install(true, false);
        let (url, requests) = serve(vec![scripted_provider::text_reply("done")]);
        let otto = Runtime::start(fixture.options(&url, &plugin_memory_config()))
            .await
            .unwrap();
        let session = otto.new_session(None).await.unwrap();
        let warnings = turn(&session, "what do you remember").await;
        assert!(warnings.is_empty(), "{warnings:?}");
        let bodies = requests.lock().unwrap().clone();
        let request = request_json(&bodies, 0);
        assert!(message_text(&request).contains(RECALL_MARKER));
        assert!(tool_names(&request).contains(&"memory_search".to_string()));
        let operations = fixture.operations();
        assert_eq!(operations.first().map(String::as_str), Some("describe"));
        assert!(operations.contains(&"recall".to_string()), "{operations:?}");
        fixture.assert_file_store_untouched();
        session.close().await.unwrap();
        otto.close().await.unwrap();
    });
}

#[test]
fn a_failing_recall_command_is_a_warning_and_the_turn_completes() {
    run(async {
        let fixture = Fixture::new();
        fixture.install(true, true);
        let (url, _) = serve(vec![scripted_provider::text_reply("done")]);
        let otto = Runtime::start(fixture.options(&url, &plugin_memory_config()))
            .await
            .unwrap();
        let session = otto.new_session(None).await.unwrap();
        let warnings = turn(&session, "hello").await;
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        session.close().await.unwrap();
        otto.close().await.unwrap();
    });
}

#[test]
fn disabled_memory_never_runs_the_package_command() {
    run(async {
        let fixture = Fixture::new();
        fixture.install(true, false);
        let (url, requests) = serve(vec![scripted_provider::text_reply("done")]);
        let memory = format!("{}\nenabled = false", plugin_memory_config());
        let otto = Runtime::start(fixture.options(&url, &memory))
            .await
            .unwrap();
        let session = otto.new_session(None).await.unwrap();
        turn(&session, "hello").await;
        let bodies = requests.lock().unwrap().clone();
        assert!(!tool_names(&request_json(&bodies, 0)).contains(&"memory_search".to_string()));
        assert!(fixture.operations().is_empty());
        fixture.assert_file_store_untouched();
        session.close().await.unwrap();
        otto.close().await.unwrap();
    });
}

#[test]
fn a_finished_turn_is_observed_with_text_tool_call_and_tool_result() {
    run(async {
        let fixture = Fixture::new();
        fixture.install(true, false);
        std::fs::create_dir_all(fixture.workspace()).unwrap();
        std::fs::write(fixture.workspace().join("notes.txt"), "file-body-marker").unwrap();
        let (url, _) = serve(vec![
            scripted_provider::tool_call_reply("call-1", "read", r#"{"path":"notes.txt"}"#),
            scripted_provider::text_reply("assistant-final-text"),
        ]);
        let otto = Runtime::start(fixture.options(&url, &plugin_memory_config()))
            .await
            .unwrap();
        let session = otto.new_session(None).await.unwrap();
        turn(&session, "user-turn-text").await;
        let observe: Vec<Value> = fixture
            .requests()
            .into_iter()
            .filter(|request| request["operation"] == "observe")
            .collect();
        assert_eq!(observe.len(), 1, "{observe:?}");
        let observations = observe[0]["request"]["observations"].as_array().unwrap();
        let has = |role: &str, needle: &str| {
            observations.iter().any(|observation| {
                observation["source"]["role"] == role
                    && observation["content"].to_string().contains(needle)
            })
        };
        assert!(has("user", "user-turn-text"), "{observations:?}");
        assert!(has("tool_call", "call-1"), "{observations:?}");
        assert!(has("tool_result", "file-body-marker"), "{observations:?}");
        assert!(has("assistant", "assistant-final-text"), "{observations:?}");
        fixture.assert_file_store_untouched();
        session.close().await.unwrap();
        otto.close().await.unwrap();
    });
}

#[test]
fn an_untrusted_package_fails_session_creation_when_required() {
    run(async {
        let fixture = Fixture::new();
        fixture.install(false, false);
        let (url, _) = serve(vec![]);
        let memory = format!("{}\nrequired = true", plugin_memory_config());
        let otto = Runtime::start(fixture.options(&url, &memory)).await;
        let error = match otto {
            Ok(otto) => {
                let created = otto.new_session(None).await;
                otto.close().await.unwrap();
                match created {
                    Ok(_) => panic!("session creation must fail"),
                    Err(error) => format!("{error} {error:?}"),
                }
            }
            Err(error) => format!("{error} {error:?}"),
        };
        assert!(error.contains("not trusted"), "{error}");
        assert!(fixture.operations().is_empty());
    });
}

// The runner build writes its warning to the process stderr, which the test
// session cannot capture; the warning text is covered by the unit test
// in `runtime/wiring/plugin_memory_tests.rs`.
#[test]
fn an_untrusted_package_gives_no_memory_tools_when_not_required() {
    run(async {
        let fixture = Fixture::new();
        fixture.install(false, false);
        let (url, requests) = serve(vec![scripted_provider::text_reply("done")]);
        let otto = Runtime::start(fixture.options(&url, &plugin_memory_config()))
            .await
            .unwrap();
        let session = otto.new_session(None).await.unwrap();
        assert!(turn(&session, "hello").await.is_empty());
        let bodies = requests.lock().unwrap().clone();
        assert!(!tool_names(&request_json(&bodies, 0)).contains(&"memory_search".to_string()));
        assert!(fixture.operations().is_empty());
        fixture.assert_file_store_untouched();
        session.close().await.unwrap();
        otto.close().await.unwrap();
    });
}

/// Two turns over a package whose recalled record has a reference. The record
/// is `active` during the first turn and `state` (with `replacement_id`)
/// before the second. Returns the text of the first and second provider
/// requests and the operations the package received.
async fn two_turns(
    declared: bool,
    state: otto_core::memory::LifecycleState,
    replacement_id: Option<&str>,
) -> (String, String, Vec<String>) {
    let fixture = Fixture::new();
    fixture.install_with(
        true,
        false,
        &fixture::Lifecycle {
            referenced: true,
            declared,
            state: Some(otto_core::memory::LifecycleState::Active),
            replacement_id: None,
        },
    );
    let (url, requests) = serve(vec![
        scripted_provider::text_reply("first answer"),
        scripted_provider::text_reply("second answer"),
    ]);
    let otto = Runtime::start(fixture.options(&url, &plugin_memory_config()))
        .await
        .unwrap();
    let session = otto.new_session(None).await.unwrap();
    let first = turn(&session, "first question").await;
    fixture.set_lifecycle(state, replacement_id.map(String::from));
    let second = turn(&session, "second question").await;
    assert!(
        first.is_empty() && second.is_empty(),
        "{first:?} {second:?}"
    );
    let bodies = requests.lock().unwrap().clone();
    let texts = (
        message_text(&request_json(&bodies, 0)),
        message_text(&request_json(&bodies, 1)),
        fixture.operations(),
    );
    session.close().await.unwrap();
    otto.close().await.unwrap();
    texts
}

#[test]
fn a_retracted_record_gets_a_notice_in_the_next_request() {
    run(async {
        let (first, second, operations) =
            two_turns(true, otto_core::memory::LifecycleState::Retracted, None).await;
        assert!(first.contains(RECALL_MARKER));
        assert!(!first.contains("memory_retraction"), "{first}");
        assert!(
            second.contains(&format!(
                "<memory_retraction id=\"{}\" revision=\"1\" reason=\"retracted\"/>",
                fixture::REFERENCED_ID
            )),
            "{second}"
        );
        assert!(
            operations.contains(&"lifecycle".to_string()),
            "{operations:?}"
        );
        assert!(
            !operations.contains(&"inspect".to_string()),
            "{operations:?}"
        );
    });
}

#[test]
fn a_superseded_record_notice_carries_the_replacement_id() {
    run(async {
        let (_, second, _) = two_turns(
            true,
            otto_core::memory::LifecycleState::Superseded,
            Some("rec-2"),
        )
        .await;
        assert!(
            second.contains(&format!(
                "<memory_retraction id=\"{}\" revision=\"1\" reason=\"superseded\" \
                 replacement_id=\"rec-2\"/>",
                fixture::REFERENCED_ID
            )),
            "{second}"
        );
    });
}

#[test]
fn a_package_without_the_lifecycle_operation_is_never_asked_and_yields_no_notice() {
    run(async {
        let (first, second, operations) =
            two_turns(false, otto_core::memory::LifecycleState::Retracted, None).await;
        assert!(first.contains(RECALL_MARKER) && second.contains(RECALL_MARKER));
        assert!(!second.contains("memory_retraction"), "{second}");
        assert!(
            !operations.contains(&"lifecycle".to_string()),
            "{operations:?}"
        );
        assert!(
            !operations.contains(&"inspect".to_string()),
            "{operations:?}"
        );
    });
}

/// The compiled `memory` executable of `plugins/markdown-memory`, or `None`
/// with the reason it is unavailable. Builds it into `out` with `bun` when
/// `bun` runs, otherwise uses an already built `bin/memory`.
fn markdown_memory_binary(out: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let plugin =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/markdown-memory");
    let built = out.join("memory");
    let bun = std::process::Command::new("bun")
        .arg("build")
        .arg(plugin.join("src/main.ts"))
        .args(["--compile", "--outfile"])
        .arg(&built)
        .output();
    match bun {
        Ok(output) if output.status.success() => return Ok(built),
        Ok(output) => {
            eprintln!(
                "bun build failed, trying plugins/markdown-memory/bin/memory: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Err(error) => eprintln!("bun is not runnable ({error}), trying bin/memory"),
    }
    let prebuilt = plugin.join("bin/memory");
    if prebuilt.is_file() {
        Ok(prebuilt)
    } else {
        Err("bun is not on PATH and plugins/markdown-memory/bin/memory is not built".into())
    }
}

/// Installs and trusts `plugins/markdown-memory` with `binary` as `bin/memory`.
fn install_markdown_memory(fixture: &Fixture, binary: &std::path::Path) {
    let plugin =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/markdown-memory");
    let source = fixture.root.path().join("markdown-memory-source");
    std::fs::create_dir_all(source.join("bin")).unwrap();
    std::fs::copy(plugin.join("plugin.json"), source.join("plugin.json")).unwrap();
    std::fs::copy(binary, source.join("bin/memory")).unwrap();
    std::fs::create_dir_all(fixture.home()).unwrap();
    let service = otto_plugin::Service::new(&fixture.home());
    service.install(source.to_str().unwrap(), None).unwrap();
    service.change("markdown-memory", "trust").unwrap();
}

#[test]
fn markdown_memory_plugin_remembers_across_sessions_and_serves_bodies() {
    markdown_memory_flow("off", "markdown_memory_plugin_remembers_across_sessions");
}

/// Why `sandbox-exec` cannot confine here (for example inside another
/// sandbox), or `None` when it can.
#[cfg(target_os = "macos")]
fn seatbelt_unavailable() -> Option<String> {
    let probe = std::process::Command::new("/usr/bin/sandbox-exec")
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .output();
    match probe {
        Ok(output) if output.status.success() => None,
        Ok(output) => Some(format!(
            "sandbox-exec rejected the probe profile: {}",
            output.status
        )),
        Err(error) => Some(format!("sandbox-exec cannot run: {error}")),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn markdown_memory_plugin_writes_both_scopes_under_seatbelt() {
    if let Some(reason) = seatbelt_unavailable() {
        eprintln!("skipped markdown_memory_plugin_writes_both_scopes_under_seatbelt: {reason}");
        return;
    }
    markdown_memory_flow(
        "seatbelt",
        "markdown_memory_plugin_writes_both_scopes_under_seatbelt",
    );
}

/// Remembers a user and a workspace memory in one session, then recalls them
/// and reads a body in a second one, with `[sandbox] driver = <driver>`.
fn markdown_memory_flow(driver: &'static str, test: &'static str) {
    let scratch = tempfile::tempdir().unwrap();
    let binary = match markdown_memory_binary(scratch.path()) {
        Ok(binary) => binary,
        Err(reason) => {
            eprintln!("skipped {test}: {reason}");
            return;
        }
    };
    run(async move {
        let fixture = Fixture::new();
        install_markdown_memory(&fixture, &binary);
        let user_body = "Prefers tabs over spaces.\nuser-body-marker-5d21";
        let workspace_body = "Builds with bun.\nworkspace-body-marker-9c44";
        let remember = |scope: &str, key: &str, text: &str| {
            serde_json::json!({"scope": scope, "key": key, "kind": "project", "text": text})
                .to_string()
        };
        let (url, requests) = serve(vec![
            scripted_provider::two_tool_call_reply(
                "call-user",
                "remember",
                &remember("user", "prefers-tabs", user_body),
                "call-workspace",
                "remember",
                &remember("workspace", "builds-with-bun", workspace_body),
            ),
            scripted_provider::text_reply("saved"),
            scripted_provider::tool_call_reply(
                "call-search",
                "memory_search",
                r#"{"id":"prefers-tabs"}"#,
            ),
            scripted_provider::text_reply("read"),
        ]);
        let config = "[memory]\nbackend = \"plugin:markdown-memory\"\nrecall_tokens = 8192\nmax_results = 64";
        let otto = Runtime::start(fixture.options_with_driver(&url, config, driver))
            .await
            .unwrap();

        let first = otto.new_session(None).await.unwrap();
        let warnings = turn(&first, "remember two things").await;
        assert!(warnings.is_empty(), "{warnings:?}");
        first.close().await.unwrap();

        assert!(
            fixture
                .home()
                .join(".otto/memory/prefers-tabs.md")
                .is_file()
        );
        assert!(
            fixture
                .workspace()
                .join(".otto/memory/builds-with-bun.md")
                .is_file()
        );
        assert!(
            fixture
                .workspace()
                .join(".otto/memory/.gitignore")
                .is_file(),
            "the workspace directory must hold .gitignore"
        );

        let second = otto.new_session(None).await.unwrap();
        let warnings = turn(&second, "what do you know").await;
        assert!(warnings.is_empty(), "{warnings:?}");
        let bodies = requests.lock().unwrap().clone();
        assert_eq!(bodies.len(), 4, "{} requests", bodies.len());
        let recalled = message_text(&request_json(&bodies, 2));
        assert!(recalled.contains("prefers-tabs"), "{recalled}");
        assert!(recalled.contains("builds-with-bun"), "{recalled}");
        assert!(recalled.contains("Prefers tabs over spaces"), "{recalled}");
        assert!(recalled.contains("Builds with bun"), "{recalled}");
        assert!(
            !recalled.contains("user-body-marker-5d21"),
            "recall returns the catalog, not the bodies"
        );
        let searched = message_text(&request_json(&bodies, 3));
        assert!(searched.contains("user-body-marker-5d21"), "{searched}");
        second.close().await.unwrap();
        otto.close().await.unwrap();
    });
}
