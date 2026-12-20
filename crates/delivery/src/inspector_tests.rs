//! Errors of the constrained worktree executor and the read-only target
//! inspector for a signaled command, sandbox denials, an invalid base and
//! empty or multi-line Git output, through a scripted `CommandExecutor`.

use super::*;
use otto_sandbox::{Denial, Error as SandboxError, ExitStatus};
use std::sync::Mutex;

/// One scripted command result: exit status, execution outcome and stdout.
type Scripted = (ExitStatus, Result<(), SandboxError>, String);

struct ScriptedExecutor {
    requests: Mutex<Vec<SandboxRequest>>,
    outputs: Mutex<Vec<Scripted>>,
}

impl ScriptedExecutor {
    fn new(outputs: Vec<Scripted>) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            outputs: Mutex::new(outputs),
        })
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

#[async_trait]
impl CommandExecutor for ScriptedExecutor {
    async fn execute(
        &self,
        request: SandboxRequest,
        streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), SandboxError>) {
        self.requests.lock().unwrap().push(request);
        let mut outputs = self.outputs.lock().unwrap();
        if outputs.is_empty() {
            let failed = ExitStatus {
                code: 99,
                ..ExitStatus::default()
            };
            return (failed, Ok(()));
        }
        let (status, result, output) = outputs.remove(0);
        let _ = streams.stdout.write_all(output.as_bytes());
        (status, result)
    }
}

fn ok(output: String) -> Scripted {
    (ExitStatus::default(), Ok(()), output)
}

fn denial() -> Denial {
    Denial {
        operation: "file-read-data".into(),
        target: ".git".into(),
    }
}

/// A canonical temporary primary checkout with a `.git` directory.
fn checkout() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let git_dir = root.join(".git");
    std::fs::create_dir(&git_dir).unwrap();
    (temp, root, git_dir)
}

/// The four `git rev-parse` outputs of a valid primary checkout, each with
/// `status` and `result`.
fn inspection_outputs(root: &Path, git_dir: &Path, status: &ExitStatus) -> Vec<Scripted> {
    [
        format!("{}\n", root.display()),
        format!("{}\n", git_dir.display()),
        format!("{}\n", git_dir.display()),
        format!("{}\n", "a".repeat(40)),
    ]
    .into_iter()
    .map(|output| (status.clone(), Ok(()), output))
    .collect()
}

async fn inspect(executor: Arc<ScriptedExecutor>, root: &Path) -> Result<(Target, String), String> {
    SandboxTargetInspector::new(executor, Vec::new())
        .inspect(root, &CancellationToken::new())
        .await
}

fn worktree_plan() -> (tempfile::TempDir, WorktreePlan) {
    let temp = tempfile::tempdir().unwrap();
    let target = Target {
        repository: temp.path().to_path_buf(),
        common_dir: temp.path().join(".git"),
    };
    let plan = plan(target, "d1", "agent/test".into()).unwrap();
    (temp, plan)
}

#[tokio::test]
async fn worktree_setup_reports_a_signaled_git_as_cancelled() {
    let (_temp, plan) = worktree_plan();
    // The sandbox reports code -1 whenever `signaled` is set.
    let signaled = ExitStatus {
        code: -1,
        signaled: true,
        signal: "terminated".into(),
        ..ExitStatus::default()
    };
    let executor = ScriptedExecutor::new(vec![(signaled, Ok(()), String::new())]);
    let error = WorktreeExecutor::new(executor, Vec::new())
        .add(&plan, &"a".repeat(40), &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error, "delivery worktree setup was cancelled");
}

#[tokio::test]
async fn worktree_setup_accepts_only_a_40_to_64_digit_hex_base() {
    let (_temp, plan) = worktree_plan();
    for base in ["g".repeat(40), "a".repeat(39), "a".repeat(65)] {
        let executor = ScriptedExecutor::new(vec![ok(String::new())]);
        let error = WorktreeExecutor::new(executor.clone(), Vec::new())
            .add(&plan, &base, &CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(error, "invalid delivery base revision", "{base}");
        assert_eq!(executor.request_count(), 0, "{base}");
    }
    for base in ["a".repeat(40), "a".repeat(64)] {
        let executor = ScriptedExecutor::new(vec![ok(String::new())]);
        WorktreeExecutor::new(executor.clone(), Vec::new())
            .add(&plan, &base, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(executor.request_count(), 1, "{base}");
    }
}

#[tokio::test]
async fn inspector_names_the_missing_repository_root_in_its_error() {
    let (_temp, root, _git_dir) = checkout();
    let executor = ScriptedExecutor::new(vec![ok(String::new())]);
    assert_eq!(
        inspect(executor, &root).await.unwrap_err(),
        "invalid delivery target: Git did not report a repository root"
    );
}

#[tokio::test]
async fn inspector_refuses_a_multi_line_path_even_when_it_exists() {
    let (_temp, root, _git_dir) = checkout();
    let multi_line = root.join("git\ndir");
    std::fs::create_dir(&multi_line).unwrap();
    let executor = ScriptedExecutor::new(inspection_outputs(
        &root,
        &multi_line,
        &ExitStatus::default(),
    ));
    assert_eq!(
        inspect(executor, &root).await.unwrap_err(),
        "invalid delivery target: Git did not report its common directory"
    );
}

#[tokio::test]
async fn inspector_refuses_git_output_that_came_with_sandbox_denials() {
    let (_temp, root, git_dir) = checkout();
    let denied = ExitStatus {
        denials: vec![denial()],
        ..ExitStatus::default()
    };
    let executor = ScriptedExecutor::new(inspection_outputs(&root, &git_dir, &denied));
    assert_eq!(
        inspect(executor.clone(), &root).await.unwrap_err(),
        "delivery target Git inspection failed"
    );
    assert_eq!(executor.request_count(), 1);

    // The same outputs with a clean status pass, so the refusal above comes
    // from the denials alone.
    let executor =
        ScriptedExecutor::new(inspection_outputs(&root, &git_dir, &ExitStatus::default()));
    let (identity, base) = inspect(executor, &root).await.unwrap();
    assert_eq!(identity.repository, root);
    assert_eq!(identity.common_dir, git_dir);
    assert_eq!(base, "a".repeat(40));
}
