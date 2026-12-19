//! Tests for the decisions `TokenSource::refresh_locked` makes under the file
//! lock (adopt the stored token, choose the refresh snapshot, decide whether
//! to persist) and for the change check in `TokenSource::refresh`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::{expiry, load};

/// A source whose refresh calls `stub` and counts the calls.
fn counting_source(
    path: PathBuf,
    credentials: Credentials,
    stub: impl Fn() -> oauth::Token + Send + Sync + 'static,
) -> (TokenSource, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let may_create_credentials = !path.exists();
    let source = TokenSource {
        path,
        may_create_credentials,
        base: CancellationToken::new(),
        refresher: Refresher::Stub(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(stub())
        })),
        credentials: tokio::sync::Mutex::new(credentials),
    };
    (source, calls)
}

/// A fixed past expiry, so every credential that carries it is expired.
fn past() -> chrono::DateTime<chrono::FixedOffset> {
    expiry("2020-01-02T03:04:05Z")
}

/// A fixed future expiry, so every credential that carries it is valid.
fn future() -> chrono::DateTime<chrono::FixedOffset> {
    expiry("2999-01-02T03:04:05Z")
}

fn credentials(account: &str, access: &str, refresh: &str, id: &str, at: &str) -> Credentials {
    Credentials {
        access_token: access.to_owned(),
        refresh_token: refresh.to_owned(),
        id_token: id.to_owned(),
        account_id: account.to_owned(),
        expiry: expiry(at),
    }
}

fn token(access: &str, refresh: &str, at: chrono::DateTime<chrono::FixedOffset>) -> oauth::Token {
    oauth::Token {
        access_token: access.to_owned(),
        refresh_token: refresh.to_owned(),
        id_token: String::new(),
        expiry: at,
    }
}

/// A valid token in the file that belongs to another account is neither
/// adopted (first and second check require the same account) nor
/// overwritten: the source refreshes its own account and the file keeps the
/// other account's credentials.
#[tokio::test]
async fn a_valid_token_of_another_account_is_not_adopted() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    let other = credentials(
        "acct-other",
        "access-other",
        "refresh-other",
        "",
        "2999-01-02T03:04:05Z",
    );
    other.save(&path).unwrap();
    let (source, calls) = counting_source(
        path.clone(),
        credentials(
            "acct-1",
            "access-old",
            "refresh-old",
            "",
            "2020-01-02T03:04:05Z",
        ),
        || token("access-new", "refresh-new", future()),
    );

    let refreshed = source.token(&CancellationToken::new()).await.unwrap();

    assert_eq!(
        refreshed,
        credentials(
            "acct-1",
            "access-new",
            "refresh-new",
            "",
            "2999-01-02T03:04:05Z"
        )
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(load(&path).unwrap(), other);
}

/// `refresh_rejected` skips the second check (`force`), so only the first
/// check can adopt: a valid token of the same account with a different
/// access token, written by another source, is returned without a refresh.
#[tokio::test]
async fn a_rejected_token_adopts_a_rotated_token_of_the_same_account() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    let rotated = credentials(
        "acct-1",
        "access-file",
        "refresh-file",
        "id-file",
        "2999-01-02T03:04:05Z",
    );
    rotated.save(&path).unwrap();
    let (source, calls) = counting_source(
        path.clone(),
        credentials(
            "acct-1",
            "access-rejected",
            "refresh-old",
            "",
            "2999-01-02T03:04:05Z",
        ),
        || token("access-new", "refresh-new", future()),
    );

    let adopted = source
        .refresh_rejected("access-rejected", &CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(adopted, rotated);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(*source.credentials.lock().await, rotated);
    assert_eq!(load(&path).unwrap(), rotated);
}

/// When the file holds the same account, refresh token and access token as
/// memory, the stored copy is the refresh snapshot: fields that the token
/// response does not carry (`id_token` here) come from the file, and the
/// rotated credentials are written back because the file still matches.
#[tokio::test]
async fn a_matching_file_is_the_snapshot_and_is_rewritten() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    credentials(
        "acct-1",
        "access-old",
        "refresh-old",
        "id-file",
        "2020-01-02T03:04:05Z",
    )
    .save(&path)
    .unwrap();
    let (source, calls) = counting_source(
        path.clone(),
        credentials(
            "acct-1",
            "access-old",
            "refresh-old",
            "id-memory",
            "2020-01-02T03:04:05Z",
        ),
        || token("access-new", "refresh-new", future()),
    );

    let refreshed = source.token(&CancellationToken::new()).await.unwrap();

    let want = credentials(
        "acct-1",
        "access-new",
        "refresh-new",
        "id-file",
        "2999-01-02T03:04:05Z",
    );
    assert_eq!(refreshed, want);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(load(&path).unwrap(), want);
}

/// When the file differs from memory in the refresh token only, memory is
/// the snapshot and the file is left alone: the result keeps memory's
/// `id_token` and, because the response carries no refresh token, memory's
/// refresh token.
#[tokio::test]
async fn a_file_with_another_refresh_token_is_neither_the_snapshot_nor_rewritten() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    let stored = credentials(
        "acct-1",
        "access-old",
        "refresh-file",
        "id-file",
        "2020-01-02T03:04:05Z",
    );
    stored.save(&path).unwrap();
    let (source, calls) = counting_source(
        path.clone(),
        credentials(
            "acct-1",
            "access-old",
            "refresh-memory",
            "id-memory",
            "2020-01-02T03:04:05Z",
        ),
        || token("access-new", "", future()),
    );

    let refreshed = source.token(&CancellationToken::new()).await.unwrap();

    assert_eq!(
        refreshed,
        credentials(
            "acct-1",
            "access-new",
            "refresh-memory",
            "id-memory",
            "2999-01-02T03:04:05Z"
        )
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(load(&path).unwrap(), stored);
}

/// A change of any one of access token, refresh token or expiry is a change
/// and is persisted; here each is the only field that changes.
#[tokio::test]
async fn a_change_of_any_single_field_is_persisted() {
    let cases: [(&str, oauth::Token, Credentials); 3] = [
        (
            "access token only",
            token("access-new", "", past()),
            credentials(
                "acct-1",
                "access-new",
                "refresh-old",
                "",
                "2020-01-02T03:04:05Z",
            ),
        ),
        (
            "refresh token only",
            token("access-old", "refresh-new", past()),
            credentials(
                "acct-1",
                "access-old",
                "refresh-new",
                "",
                "2020-01-02T03:04:05Z",
            ),
        ),
        (
            "expiry only",
            token("access-old", "", future()),
            credentials(
                "acct-1",
                "access-old",
                "refresh-old",
                "",
                "2999-01-02T03:04:05Z",
            ),
        ),
    ];
    for (label, response, want) in cases {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("chatgpt.json");
        let (source, calls) = counting_source(
            path.clone(),
            credentials(
                "acct-1",
                "access-old",
                "refresh-old",
                "",
                "2020-01-02T03:04:05Z",
            ),
            move || response.clone(),
        );

        let refreshed = source.token(&CancellationToken::new()).await.unwrap();

        assert_eq!(refreshed, want, "{label}");
        assert_eq!(calls.load(Ordering::SeqCst), 1, "{label}");
        assert_eq!(load(&path), Ok(want), "{label}");
    }
}
