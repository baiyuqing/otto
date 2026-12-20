//! The close contract of `otto_controller::fixtures::runtime_session`, which
//! the memory integration tests rely on: `Session::close` closes the
//! session's controller, and `Runtime::close` closes every session that is
//! still open, however many were opened.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use otto_assembly::fixtures::scripted_provider;
use otto_controller::approval::ApprovalDecision;
use otto_controller::fixtures::runtime_session::{Options, Runtime, Session};
use tokio_util::sync::CancellationToken;

fn options(root: &std::path::Path, url: &str) -> Options {
    let home = root.join("home");
    let workspace = root.join("workspace");
    std::fs::create_dir_all(home.join(".config/otto")).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let origin = url::Url::parse(url).unwrap().origin().ascii_serialization();
    std::fs::write(
        home.join(".config/otto/config.toml"),
        format!(
            "default_model = \"test/offline-test\"\n[providers.test]\ntype = \
            \"openai-compatible\"\nbase_url = \"{url}\"\napi_key_env = \"TEST_KEY\"\n\
            trusted_origins = [\"{origin}\"]\nallow_http_origins = [\"{origin}\"]\n\
            [providers.test.models.offline-test]\n[sandbox]\ndriver = \"off\"\n\
            [agents]\nenabled = false\n"
        ),
    )
    .unwrap();
    Options {
        workspace,
        environment: vec![
            ("HOME".to_string(), home.to_string_lossy().into_owned()),
            ("TEST_KEY".to_string(), "offline-placeholder".to_string()),
        ],
        memory_injection: None,
    }
}

/// The result of one prompt, bounded so that an open session that reaches
/// the provider cannot hang the test.
async fn prompt(session: &Session) -> Result<otto_controller::approval::Stop, String> {
    tokio::time::timeout(
        Duration::from_secs(60),
        session.prompt("hello", &mut |_| {}, &CancellationToken::new(), |_| async {
            ApprovalDecision::Deny
        }),
    )
    .await
    .expect("the prompt ends")
}

#[test]
fn closing_a_session_or_the_runtime_closes_every_open_controller() {
    // Startup composes a large future; give it its own stack.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(close_contract())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn close_contract() {
    let (url, _requests) = scripted_provider::serve(scripted_provider::Script {
        replies: vec![scripted_provider::text_reply("done")],
        served: Arc::new(AtomicUsize::new(0)),
    });
    let directory = tempfile::tempdir().unwrap();
    let otto = Runtime::start(options(directory.path(), &url))
        .await
        .unwrap();

    let closed_alone = otto.new_session(None).await.unwrap();
    closed_alone.close().await.unwrap();
    assert_eq!(
        prompt(&closed_alone).await.unwrap_err(),
        otto_controller::CLOSED
    );

    let first = otto.new_session(None).await.unwrap();
    let second = otto.new_session(None).await.unwrap();
    otto.close().await.unwrap();
    for session in [&first, &second] {
        assert_eq!(prompt(session).await.unwrap_err(), otto_controller::CLOSED);
    }
}
