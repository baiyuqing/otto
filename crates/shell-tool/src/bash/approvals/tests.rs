//! Unit tests for the approval state of [`BashApprovals`]: request reuse,
//! the pending snapshots, reserve, revoke and the withdrawal wait.

use super::*;
use otto_tool::approval::RevocableApprovals;

/// An executor for tests that only exercise approval state; it runs nothing.
struct UnusedExecutor;

#[async_trait::async_trait]
impl CommandExecutor for UnusedExecutor {
    async fn execute(
        &self,
        _request: Request,
        _streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        unreachable!("approval state tests run no command")
    }
}

fn approvals() -> BashApprovals {
    BashApprovals::new(Arc::new(UnusedExecutor), Vec::new())
}

const NOT_PENDING: &str = "approval is no longer pending";

#[test]
fn request_reuses_the_id_only_for_the_same_command_and_read_path() {
    let approvals = approvals();
    assert_eq!(
        approvals.request("session-1", "cat notes.txt"),
        "approval-1"
    );
    assert_eq!(
        approvals.request_read_path("session-1", "cat notes.txt", "/workspace/notes.txt"),
        "approval-2"
    );
    assert_eq!(
        approvals.request_read_path("session-1", "cat notes.txt", "/workspace/notes.txt"),
        "approval-2"
    );
    assert_eq!(
        approvals.request("session-1", "cat notes.txt"),
        "approval-3"
    );
    assert_eq!(
        approvals.request("session-1", "cat notes.txt"),
        "approval-3"
    );
}

#[test]
fn pending_command_returns_the_command_of_the_exact_request() {
    let approvals = approvals();
    let id = approvals.request("session-1", "git push");
    assert_eq!(
        approvals.pending_command("session-1", &id),
        Some("git push".to_string())
    );
    assert_eq!(approvals.pending_command("session-1", "approval-9"), None);
    assert_eq!(approvals.pending_command("session-2", &id), None);

    approvals.approve("session-1", &id).expect("approve");
    assert_eq!(
        approvals.pending_command("session-1", &id),
        Some("git push".to_string()),
        "a granted request still reports its command"
    );
}

#[test]
fn pending_read_path_returns_the_path_or_empty_for_an_elevated_request() {
    let approvals = approvals();
    let id = approvals.request_read_path("session-1", "cat a.txt", "/workspace/a.txt");
    assert_eq!(
        approvals.pending_read_path("session-1", &id),
        Some("/workspace/a.txt".to_string())
    );
    assert_eq!(approvals.pending_read_path("session-1", "approval-9"), None);
    assert_eq!(approvals.pending_read_path("session-2", &id), None);

    let elevated = approvals.request("session-1", "git push");
    assert_eq!(
        approvals.pending_read_path("session-1", &elevated),
        Some(String::new())
    );
}

#[test]
fn pending_snapshots_only_an_ungranted_undecided_request() {
    let approvals = approvals();
    assert_eq!(approvals.pending("session-1"), None);
    let id = approvals.request_read_path("session-1", "cat a.txt", "/workspace/a.txt");
    assert_eq!(
        approvals.pending("session-1"),
        Some((
            "approval-1".to_string(),
            "cat a.txt".to_string(),
            "/workspace/a.txt".to_string()
        ))
    );
    assert_eq!(approvals.pending("session-2"), None);

    approvals.approve("session-1", &id).expect("approve");
    assert_eq!(approvals.pending("session-1"), None, "granted");

    let id = approvals.request("session-1", "git push");
    approvals.reserve("session-1", &id).expect("reserve");
    assert_eq!(approvals.pending("session-1"), None, "deciding");
}

#[test]
fn reserve_accepts_only_the_exact_ungranted_undecided_request() {
    let approvals = approvals();
    assert_eq!(
        approvals.reserve("session-1", "approval-1"),
        Err(NOT_PENDING)
    );

    let id = approvals.request("session-1", "git push");
    assert_eq!(
        approvals.reserve("session-1", "approval-9"),
        Err(NOT_PENDING)
    );
    assert_eq!(approvals.reserve("session-2", &id), Err(NOT_PENDING));
    assert_eq!(approvals.reserve("session-1", &id), Ok(()));
    assert_eq!(approvals.reserve("session-1", &id), Err(NOT_PENDING));
    assert_eq!(
        approvals.pending_command("session-1", &id),
        Some("git push".to_string()),
        "reserve keeps the request"
    );

    let granted = approvals.request("session-1", "git status");
    approvals.approve("session-1", &granted).expect("approve");
    assert_eq!(approvals.reserve("session-1", &granted), Err(NOT_PENDING));
}

#[test]
fn revoke_withdraws_only_the_exact_ungranted_undecided_request() {
    let approvals = approvals();
    assert_eq!(
        approvals.revoke("session-1", "approval-1"),
        Err(NOT_PENDING)
    );

    let id = approvals.request("session-1", "git push");
    assert_eq!(
        approvals.revoke("session-1", "approval-9"),
        Err(NOT_PENDING)
    );
    assert_eq!(approvals.revoke("session-2", &id), Err(NOT_PENDING));
    assert_eq!(approvals.pending_count("session-1"), 1);
    assert_eq!(approvals.revoke("session-1", &id), Ok(()));
    assert_eq!(approvals.pending_count("session-1"), 0);
    assert_eq!(approvals.pending_command("session-1", &id), None);
    assert_eq!(approvals.revoke("session-1", &id), Err(NOT_PENDING));

    let granted = approvals.request("session-1", "git status");
    approvals.approve("session-1", &granted).expect("approve");
    assert_eq!(approvals.revoke("session-1", &granted), Err(NOT_PENDING));
    assert!(approvals.take("session-1", "git status"), "the grant stays");

    let deciding = approvals.request("session-1", "git fetch");
    approvals.reserve("session-1", &deciding).expect("reserve");
    assert_eq!(approvals.revoke("session-1", &deciding), Err(NOT_PENDING));
    assert_eq!(
        approvals.pending_command("session-1", &deciding),
        Some("git fetch".to_string())
    );
}

#[test]
fn revocable_approvals_trait_revokes_through_bash_approvals() {
    let approvals = approvals();
    let id = approvals.request("session-1", "git push");
    let revocable: &dyn RevocableApprovals = &approvals;
    assert_eq!(
        revocable.revoke("session-1", "approval-9"),
        Err(NOT_PENDING)
    );
    assert_eq!(approvals.pending_count("session-1"), 1);
    assert_eq!(revocable.revoke("session-1", &id), Ok(()));
    assert_eq!(approvals.pending_count("session-1"), 0);
}

#[tokio::test(start_paused = true)]
async fn withdrawn_waits_until_the_request_is_revoked() {
    let approvals = Arc::new(approvals());
    let id = approvals.request("session-1", "git push");
    let waiter = {
        let approvals = approvals.clone();
        let id = id.clone();
        tokio::spawn(async move { approvals.withdrawn("session-1", &id).await })
    };
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!waiter.is_finished(), "withdrawn returned while pending");

    approvals.revoke("session-1", &id).expect("revoke");
    tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("withdrawn returns after revoke")
        .expect("waiter task");
}
