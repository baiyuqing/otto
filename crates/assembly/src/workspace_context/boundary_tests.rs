//! Exact boundaries of the environment section: XML escaping, the platform
//! name, the git deadline, the dirty count, the listing cap and the
//! instruction file cap.

use super::*;
use otto_sandbox::{Error, ExitStatus, Request, Streams};

/// Answers each git command after `delay` of tokio time with the next
/// queued stdout text.
struct DelayedExecutor {
    delay: Duration,
    outputs: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl CommandExecutor for DelayedExecutor {
    async fn execute(
        &self,
        _request: Request,
        streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        tokio::time::sleep(self.delay).await;
        let text = {
            let mut outputs = self.outputs.lock().unwrap();
            if outputs.is_empty() {
                String::new()
            } else {
                outputs.remove(0)
            }
        };
        let _ = streams.stdout.write_all(text.as_bytes());
        (ExitStatus::default(), Ok(()))
    }
}

fn executor(delay: Duration, outputs: &[&str]) -> Arc<dyn CommandExecutor> {
    Arc::new(DelayedExecutor {
        delay,
        outputs: std::sync::Mutex::new(outputs.iter().map(|text| text.to_string()).collect()),
    })
}

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-03-04T05:06:07Z")
        .expect("timestamp")
        .with_timezone(&Utc)
}

async fn git_line(executor: &Arc<dyn CommandExecutor>) -> Option<String> {
    let environment = vec!["PATH=/usr/bin".to_string()];
    git_status_line("/workspace", Some(executor), Some(&environment)).await
}

#[test]
fn every_xml_special_character_is_escaped() {
    assert_eq!(escape_xml("a&b<c>d'e\"f"), "a&amp;b&lt;c&gt;d&#39;e&#34;f");
    assert_eq!(escape_xml("it's"), "it&#39;s");
}

#[test]
fn the_platform_is_darwin_on_macos_and_the_target_os_elsewhere() {
    let expected = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    assert_eq!(platform_name(), expected);
    assert!(!platform_name().is_empty());
}

#[tokio::test]
async fn the_environment_header_names_the_platform() {
    let dir = tempfile::tempdir().expect("temp dir");
    let workspace = Workspace::new(dir.path()).expect("workspace");
    let root = workspace.root().to_string_lossy().into_owned();
    let got = workspace_context_for(&root, now(), None, None, &workspace).await;
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    assert!(
        got.contains(&format!(
            "<platform>{platform}</platform>\n<date>2026-03-04</date>\n"
        )),
        "{got}"
    );
}

/// The two git commands share a deadline two seconds after the start. A git
/// that answers after one second is reported; one that answers after three
/// is not.
#[tokio::test(start_paused = true)]
async fn the_git_line_waits_up_to_the_two_second_deadline() {
    let prompt = executor(Duration::from_millis(900), &["main\n", " M a.txt\n"]);
    assert_eq!(
        git_line(&prompt).await.as_deref(),
        Some("git: main, 1 modified")
    );

    let slow = executor(Duration::from_secs(3), &["main\n", ""]);
    assert_eq!(git_line(&slow).await, None);
}

#[tokio::test]
async fn the_dirty_count_counts_non_blank_status_lines() {
    let status = executor(
        Duration::ZERO,
        &["main\n", " M a.txt\n?? b.txt\nA  c.txt\n"],
    );
    assert_eq!(
        git_line(&status).await.as_deref(),
        Some("git: main, 3 modified")
    );

    let clean = executor(Duration::ZERO, &["main\n", "\n\n"]);
    assert_eq!(
        git_line(&clean).await.as_deref(),
        Some("git: main, 0 modified")
    );
}

#[test]
fn exactly_the_listing_cap_is_listed_without_a_truncation_line() {
    let dir = tempfile::tempdir().expect("temp dir");
    for index in 0..MAX_WORKSPACE_LISTING_ENTRIES {
        std::fs::write(dir.path().join(format!("file-{index:04}")), "").expect("write");
    }
    let workspace = Workspace::new(dir.path()).expect("workspace");
    let expected: String = (0..MAX_WORKSPACE_LISTING_ENTRIES)
        .map(|index| format!("file-{index:04}\n"))
        .collect();
    assert_eq!(workspace_listing(&workspace), expected);
}

#[test]
fn an_instruction_file_of_exactly_the_cap_is_embedded_whole() {
    let dir = tempfile::tempdir().expect("temp dir");
    let content = "x".repeat(MAX_WORKSPACE_CONTEXT_FILE_BYTES);
    std::fs::write(dir.path().join("AGENTS.md"), &content).expect("write");
    let workspace = Workspace::new(dir.path()).expect("workspace");
    assert_eq!(
        read_workspace_doc_file(&workspace, "AGENTS.md").as_deref(),
        Some(content.as_str())
    );

    std::fs::write(dir.path().join("AGENTS.md"), format!("{content}y")).expect("write");
    assert_eq!(
        read_workspace_doc_file(&workspace, "AGENTS.md"),
        Some(format!(
            "{content}\n[truncated: {} bytes, showing first {MAX_WORKSPACE_CONTEXT_FILE_BYTES}]",
            MAX_WORKSPACE_CONTEXT_FILE_BYTES + 1
        ))
    );
}
