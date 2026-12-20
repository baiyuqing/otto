//! Exit codes and output of `otto login`/`otto logout` through the public
//! entry points, which build the production service. Every case stops before
//! the sign-in flow, so no browser or network is used.

use super::*;
use otto_assembly::fixtures;
use otto_auth::Credentials;

async fn run(home: &Path, args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|value| (*value).to_owned()).collect();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run_auth_command(
        &args,
        &mut stdout,
        &mut stderr,
        &home.to_string_lossy(),
        &CancellationToken::new(),
    )
    .await;
    (
        code,
        String::from_utf8(stdout).expect("stdout"),
        String::from_utf8(stderr).expect("stderr"),
    )
}

#[tokio::test]
async fn login_status_with_stored_credentials_exits_zero() {
    let home = tempfile::tempdir().expect("home");
    Credentials {
        account_id: "acct-synthetic".to_owned(),
        ..Credentials::default()
    }
    .save(&auth::path_for_home(home.path()))
    .expect("save");
    let (code, stdout, stderr) = run(home.path(), &["login", "--status"]).await;
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (0, "Signed in to ChatGPT.\n", "")
    );
}

#[tokio::test]
async fn login_status_without_credentials_exits_one() {
    let home = tempfile::tempdir().expect("home");
    let (code, stdout, stderr) = run(home.path(), &["login", "-status"]).await;
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (1, "Not signed in to ChatGPT. Run 'otto login'.\n", "")
    );
}

#[tokio::test]
async fn an_unknown_flag_exits_two_through_the_public_entry_point() {
    let home = tempfile::tempdir().expect("home");
    let (code, stdout, stderr) = run(home.path(), &["login", "--nope"]).await;
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (2, "", "flag provided but not defined: --nope\n")
    );
}

/// Parsing stops at the first non-flag argument: the rest is ignored, and a
/// later flag is not parsed.
#[tokio::test]
async fn a_positional_argument_ends_flag_parsing() {
    let home = tempfile::tempdir().expect("home");
    let (code, stdout, stderr) = run(home.path(), &["logout", "extra", "--nope"]).await;
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (0, "Not signed in to ChatGPT.\n", "")
    );
    let (code, stdout, _) = run(home.path(), &["login", "--status", "extra"]).await;
    assert_eq!(
        (code, stdout.as_str()),
        (1, "Not signed in to ChatGPT. Run 'otto login'.\n")
    );
}

async fn controller(
    workspace: &Path,
    sessions: &Path,
    auth_path: &Path,
    dynamic: bool,
) -> Controller {
    let mut builder = fixtures::builder(workspace, sessions);
    builder.shared_mut().auth_path = auth_path.to_string_lossy().into_owned();
    let runtime = fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let mut info = builder.runtime_info(&runtime);
    info.provider = otto_config::PROVIDER_CHATGPT.to_owned();
    Controller::new(builder, dynamic, session, runner, info)
}

async fn repl(controller: &Controller, args: &str) -> (String, String, Result<(), ReplError>) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let result = repl_login(
        controller,
        &mut stdout,
        &mut stderr,
        args,
        &CancellationToken::new(),
    )
    .await;
    (
        String::from_utf8(stdout).expect("stdout"),
        String::from_utf8(stderr).expect("stderr"),
        result,
    )
}

#[tokio::test]
async fn the_repl_login_entry_point_reports_status_and_a_closed_boundary() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let home = tempfile::tempdir().expect("home");
    let path = auth::path_for_home(home.path());

    let open = controller(workspace.path(), sessions.path(), &path, true).await;
    let (stdout, stderr, result) = repl(&open, "status").await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stdout, "Not signed in to ChatGPT. Run 'otto login'.\n");
    assert_eq!(stderr, "");
    let (stdout, stderr, result) = repl(&open, "other").await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        (stdout.as_str(), stderr.as_str()),
        ("", "usage: /login [status]\n")
    );

    let closed = controller(workspace.path(), sessions.path(), &path, false).await;
    let (stdout, _, result) = repl(&closed, "").await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stdout, format!("{}\n", AuthError::InteractiveUnavailable));
}
