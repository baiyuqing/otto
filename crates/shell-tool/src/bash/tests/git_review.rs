//! Tests for the git facts `approval_spec_async` adds to a git command's
//! approval details.

use super::*;

/// The `git -c core.fsmonitor=false` words `run_git` puts before the query.
const GIT_PREFIX: usize = 3;

/// An executor that answers the review queries. A query whose answer is
/// `None` exits with status 128, which makes that fact unavailable.
fn git_executor(branch: bool, remotes: bool, working_diff: String) -> Arc<FakeExecutor> {
    Arc::new(FakeExecutor::behaving(Box::new(
        move |request, streams, _| {
            let args: Vec<&str> = request.argv[GIT_PREFIX..]
                .iter()
                .map(String::as_str)
                .collect();
            let reply = if args == ["rev-parse", "--abbrev-ref", "HEAD"] {
                branch.then(|| "feature\n".to_owned())
            } else if args == ["remote", "-v"] {
                remotes.then(|| {
                    "origin\t/srv/repo.git (fetch)\norigin\t/srv/repo.git (push)\n".to_owned()
                })
            } else if args.contains(&"@{upstream}") {
                Some("+outgoing change\n".to_owned())
            } else if args.contains(&"diff") {
                Some(working_diff.clone())
            } else {
                None
            };
            Box::pin(async move {
                match reply {
                    Some(body) => {
                        streams.stdout.write_all(body.as_bytes()).unwrap();
                        (ExitStatus::default(), Ok(()))
                    }
                    None => (
                        ExitStatus {
                            code: 128,
                            ..ExitStatus::default()
                        },
                        Ok(()),
                    ),
                }
            })
        },
    )))
}

async fn git_details(executor: Arc<FakeExecutor>) -> serde_json::Value {
    let (_dir, workspace) = temp_workspace();
    let approvals = Arc::new(BashApprovals::new(executor.clone(), Vec::new()));
    let tool = bash(&workspace, executor, &[], 1024, &[]).with_approvals("s1", approvals);
    let spec = tool
        .approval_spec_async(
            &raw(r#"{"command":"git push origin main"}"#),
            &CancellationToken::new(),
        )
        .await
        .unwrap()
        .expect("git push needs approval");
    serde_json::from_str(&spec.details).unwrap()
}

fn file_paths(details: &serde_json::Value) -> Vec<String> {
    details["native_facts"]["files"]
        .as_array()
        .expect("files is an array")
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_owned())
        .collect()
}

/// A diff body of 1998 bytes: above 1036 bytes and below the 12 KiB fact
/// limit, so it is kept whole.
fn medium_diff() -> String {
    "+line\n".repeat(333)
}

#[tokio::test]
async fn available_branch_and_remotes_replace_the_git_file_facts() {
    let diff = medium_diff();
    let details = git_details(git_executor(true, true, diff.clone())).await;
    let git = &details["native_facts"]["git"];
    assert_eq!(
        git["branch"],
        json!({"body": "feature\n", "sha256": otto_approval::digest("feature\n")})
    );
    assert_eq!(
        git["working_diff"],
        json!({"body": diff, "sha256": otto_approval::digest(&diff)})
    );
    assert_eq!(details["native_facts"]["files"], json!([]));
}

#[tokio::test]
async fn an_unavailable_branch_keeps_the_git_file_facts() {
    let details = git_details(git_executor(false, true, medium_diff())).await;
    assert_eq!(
        details["native_facts"]["git"]["branch"],
        json!({"unavailable": true})
    );
    assert_eq!(file_paths(&details), [".git/HEAD", ".git/config"]);
}

#[tokio::test]
async fn unavailable_remotes_keep_the_git_file_facts() {
    let details = git_details(git_executor(true, false, medium_diff())).await;
    assert_eq!(
        details["native_facts"]["git"]["remotes"],
        json!({"unavailable": true})
    );
    assert_eq!(file_paths(&details), [".git/HEAD", ".git/config"]);
}
