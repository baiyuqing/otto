//! Image attachment policy, read-grant admission against the read denylist,
//! decision reservation and `approve_bash_always_while_waiting`.

use super::*;
use otto_sandbox::read_denylist::ReadDenylist;

/// The tempdir path with symlinks resolved, so it matches the canonical
/// paths the read denylist compares.
fn canonical(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().canonicalize().expect("canonical tempdir")
}

#[tokio::test]
async fn image_attachments_must_be_absolute_outside_the_denylist_and_the_controller_open() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let home = canonical(&workspace);
    // The fixture builder uses the workspace as the home directory.
    let controller = controller(&home, sessions.path()).await;
    let public = home.join("pictures").join("image.png");
    let private = home.join(".ssh").join("image.png");

    assert!(controller.can_read_image_attachment(&public));
    assert!(!controller.can_read_image_attachment(&private));
    assert!(!controller.can_read_image_attachment(Path::new("image.png")));
    assert!(!controller.can_read_image_attachment(Path::new("pictures/image.png")));

    controller.close().expect("close");
    assert!(!controller.can_read_image_attachment(&public));
}

#[tokio::test]
async fn a_read_grant_is_refused_for_a_path_the_denylist_does_not_cover() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let home = canonical(&workspace);
    let readable = home.join("cache");
    let denied = home.join(".ssh");
    std::fs::create_dir(&readable).expect("readable dir");
    std::fs::create_dir(&denied).expect("denied dir");
    let (control, calls) = FakeSandbox::with_read_denylist(
        seatbelt_info(SandboxNetwork::Allowed),
        ReadDenylist::new(home.clone(), Vec::new()),
    );
    let controller = controller(&home, sessions.path())
        .await
        .with_sandbox_control(control);

    assert_eq!(
        controller
            .amend_sandbox(SandboxChange::AllowReadPath(
                readable.to_string_lossy().into_owned()
            ))
            .await,
        Err("path is already readable; no read_paths entry is needed".to_string())
    );
    assert_eq!(*calls.lock().expect("calls"), 0);
    assert!(!controller.config_path().exists());

    let denied = denied.to_string_lossy().into_owned();
    controller
        .amend_sandbox(SandboxChange::AllowReadPath(denied.clone()))
        .await
        .expect("a covered path is granted");
    assert_eq!(*calls.lock().expect("calls"), 1);
    let written = std::fs::read_to_string(controller.config_path()).expect("config");
    assert!(written.contains(&denied), "{written}");
}

#[tokio::test]
async fn reserve_approval_marks_a_pending_request_as_deciding_once() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let (controller, approvals, _) =
        controller_with_approvals(workspace.path(), sessions.path()).await;
    let session_id = controller.info().session_id;

    assert_eq!(
        controller.reserve_approval("approval-99"),
        Err("approval is no longer pending".to_string())
    );
    let id = approvals.request(&session_id, "git push");
    assert_eq!(controller.reserve_approval(&id), Ok(()));
    assert_eq!(approvals.pending(&session_id), None);
    assert_eq!(
        controller.reserve_approval(&id),
        Err("approval is no longer pending".to_string())
    );
}

#[tokio::test]
async fn approve_always_while_waiting_excludes_and_grants_a_command_request() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let (controller, approvals, calls) =
        controller_with_approvals(workspace.path(), sessions.path()).await;
    let session_id = controller.info().session_id;
    let id = approvals.request(&session_id, "acme-cli auth status");
    // The waiting turn holds the admission; this call must not need one.
    let _admission = controller.begin_operation().expect("admit turn");

    let message = controller
        .approve_bash_always_while_waiting(&id)
        .await
        .expect("approve");

    assert_eq!(
        message,
        format!(
            "The user approved {id} and excluded 'acme-cli auth status' from the sandbox. Retry the same Bash command now."
        )
    );
    assert_eq!(*calls.lock().expect("calls"), 1);
    let written = std::fs::read_to_string(controller.config_path()).expect("config");
    assert!(
        written.contains("excluded_commands = ['acme-cli auth status']"),
        "{written}"
    );
    assert!(approvals.take(&session_id, "acme-cli auth status"));
}

#[tokio::test]
async fn approve_always_while_waiting_leaves_a_read_request_to_the_turn() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let outside = tempfile::tempdir().expect("outside");
    let path = canonical(&outside).to_string_lossy().into_owned();
    let (controller, approvals, calls) =
        controller_with_approvals(workspace.path(), sessions.path()).await;
    let session_id = controller.info().session_id;
    let id = approvals.request_read_path(&session_id, "cat fixture", &path);

    let message = controller
        .approve_bash_always_while_waiting(&id)
        .await
        .expect("approve");

    assert_eq!(
        message,
        format!(
            "The user approved {id} for persistent sandbox read access. Retry the same Bash call inside the sandbox now."
        )
    );
    assert_eq!(*calls.lock().expect("calls"), 0);
    assert!(!controller.config_path().exists());
    assert!(!approvals.take_read_path(&session_id, "cat fixture", &path));
    assert_eq!(
        approvals.pending(&session_id),
        Some((id, "cat fixture".to_string(), path))
    );
}
