//! Boundary tests for the credential file helpers in `lib.rs`: the lock
//! cancellation check, the `Debug` text, the length budget, the write size
//! limit, the open-error mapping in `load` and `capture_auth_credentials`.
//! All values are synthetic and every file lives in a tempfile directory.

use std::time::Duration;

use otto_redact::safetext::MAX_DYNAMIC_VALUE_BYTES;
use tokio_util::sync::CancellationToken;

use super::*;

/// Calls `lock_credentials` while another descriptor holds the lock, so the
/// first attempt returns `EWOULDBLOCK` and the cancellation check runs.
async fn lock_while_held(
    cancel: &CancellationToken,
    base: Option<&CancellationToken>,
) -> Option<AuthError> {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    let never = CancellationToken::new();
    let _held = lock_credentials(&path, &never, None).await.unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        lock_credentials(&path, cancel, base),
    )
    .await
    .expect("a cancelled token must end the wait for the lock")
    .err()
}

#[tokio::test]
async fn lock_credentials_returns_cancelled_when_only_the_call_token_is_cancelled() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        lock_while_held(&cancel, None).await,
        Some(AuthError::Cancelled)
    );
}

#[tokio::test]
async fn lock_credentials_returns_cancelled_when_only_the_base_token_is_cancelled() {
    let cancel = CancellationToken::new();
    let base = CancellationToken::new();
    base.cancel();
    assert_eq!(
        lock_while_held(&cancel, Some(&base)).await,
        Some(AuthError::Cancelled)
    );
}

/// The `Debug` text names each field by its byte length and prints the expiry
/// in the stored `time.RFC3339Nano` form.
#[test]
fn debug_prints_the_exact_length_fields_and_the_expiry() {
    let rendered = format!(
        "{:?}",
        Credentials {
            access_token: "access-secret".to_owned(),
            refresh_token: "refresh-secret".to_owned(),
            id_token: "id-secret".to_owned(),
            account_id: "acct-secret".to_owned(),
            expiry: expiry("2030-01-02T03:04:05.5Z"),
        }
    );
    assert_eq!(
        rendered,
        "Credentials { access_token_bytes: 13, refresh_token_bytes: 14, id_token_bytes: 9, \
         account_id_bytes: 11, expiry: \"2030-01-02T03:04:05.5Z\" }"
    );
}

fn with_lengths(access: usize, refresh: usize) -> Credentials {
    Credentials {
        access_token: "a".repeat(access),
        refresh_token: "r".repeat(refresh),
        ..Credentials::default()
    }
}

/// The four token fields together may hold at most
/// `MAX_CREDENTIAL_FILE_BYTES` bytes; exactly the limit is within bounds.
#[test]
fn within_bounds_accepts_a_total_of_exactly_the_limit() {
    assert!(with_lengths(MAX_CREDENTIAL_FILE_BYTES, 0).within_bounds());
    let half = MAX_CREDENTIAL_FILE_BYTES / 2;
    assert!(with_lengths(half, MAX_CREDENTIAL_FILE_BYTES - half).within_bounds());
    let mut four = Credentials {
        access_token: "a".repeat(half),
        refresh_token: "r".repeat(half / 2),
        id_token: "i".repeat(half / 4),
        ..Credentials::default()
    };
    four.account_id = "c".repeat(MAX_CREDENTIAL_FILE_BYTES - half - half / 2 - half / 4);
    assert!(four.within_bounds());
}

/// Fields that each fit alone but together exceed the limit are rejected.
#[test]
fn within_bounds_rejects_a_total_over_the_limit() {
    assert!(!with_lengths(MAX_CREDENTIAL_FILE_BYTES + 1, 0).within_bounds());
    let half = MAX_CREDENTIAL_FILE_BYTES / 2;
    assert!(!with_lengths(half, MAX_CREDENTIAL_FILE_BYTES - half + 1).within_bounds());
    assert!(!with_lengths(600_000, 600_000).within_bounds());
    let four = Credentials {
        access_token: "a".repeat(300_000),
        refresh_token: "r".repeat(300_000),
        id_token: "i".repeat(300_000),
        account_id: "c".repeat(300_000),
        ..Credentials::default()
    };
    assert!(!four.within_bounds());
}

/// `MAX_CREDENTIAL_FILE_BYTES` bytes are written; one byte more is refused
/// before any file is created.
#[test]
fn write_secret_file_accepts_exactly_the_size_limit_and_rejects_one_byte_more() {
    let directory = tempfile::tempdir().unwrap();
    let at_limit = directory.path().join("at-limit.json");
    let data = vec![b'x'; MAX_CREDENTIAL_FILE_BYTES];
    assert_eq!(write_secret_file(&at_limit, &data), Ok(()));
    assert_eq!(std::fs::read(&at_limit).unwrap(), data);

    let over_limit = directory.path().join("over-limit.json");
    let data = vec![b'x'; MAX_CREDENTIAL_FILE_BYTES + 1];
    assert_eq!(
        write_secret_file(&over_limit, &data),
        Err(AuthError::CredentialsPersistence)
    );
    assert!(!over_limit.exists());
}

/// Only a missing file is `NoCredentials`. An open that fails because a path
/// component is a regular file (`ENOTDIR`) is `CredentialsUnavailable`.
#[test]
fn load_maps_an_open_error_other_than_not_found_to_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("auth");
    std::fs::write(&parent, "a regular file").unwrap();
    assert_eq!(
        load(&parent.join("chatgpt.json")),
        Err(AuthError::CredentialsUnavailable)
    );
}

#[test]
fn capture_of_a_missing_file_keeps_the_path_and_stays_complete() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("absent.json");
    let captured = capture_auth_credentials(&path);
    assert_eq!(captured.path, path.to_string_lossy());
    assert!(captured.complete);
    assert!(!captured.loaded);
    assert_eq!(captured.credentials, Credentials::default());
    assert!(captured.redaction_values.is_empty());
}

#[test]
fn capture_of_stored_credentials_loads_them_and_lists_every_value_longest_first() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    let stored = Credentials {
        access_token: "access-fixture".to_owned(),
        refresh_token: "refresh-fixture".to_owned(),
        id_token: "header.payload.sig".to_owned(),
        account_id: "acct-fixture".to_owned(),
        expiry: expiry("2030-01-02T03:04:05Z"),
    };
    stored.save(&path).unwrap();

    let captured = capture_auth_credentials(&path);
    assert_eq!(captured.path, path.to_string_lossy());
    assert!(captured.complete);
    assert!(captured.loaded);
    assert_eq!(captured.credentials, stored);
    assert_eq!(
        captured.redaction_values,
        [
            "header.payload.sig",
            "refresh-fixture",
            "access-fixture",
            "acct-fixture"
        ]
    );
}

/// A value of exactly `MAX_DYNAMIC_VALUE_BYTES` bytes is within the exact
/// redaction bound, so the capture stays complete and loaded.
#[test]
fn capture_accepts_a_value_of_exactly_the_dynamic_value_bound() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    let stored = Credentials {
        access_token: "a".repeat(MAX_DYNAMIC_VALUE_BYTES),
        ..Credentials::default()
    };
    stored.save(&path).unwrap();

    let captured = capture_auth_credentials(&path);
    assert!(captured.complete);
    assert!(captured.loaded);
    assert_eq!(captured.credentials, stored);
    assert_eq!(
        captured.redaction_values,
        std::slice::from_ref(&stored.access_token)
    );
}

#[test]
fn capture_of_a_value_over_the_dynamic_value_bound_is_incomplete_and_not_loaded() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chatgpt.json");
    Credentials {
        access_token: "a".repeat(MAX_DYNAMIC_VALUE_BYTES + 1),
        ..Credentials::default()
    }
    .save(&path)
    .unwrap();

    let captured = capture_auth_credentials(&path);
    assert_eq!(captured.path, path.to_string_lossy());
    assert!(!captured.complete);
    assert!(!captured.loaded);
    assert_eq!(captured.credentials, Credentials::default());
    assert!(captured.redaction_values.is_empty());
}
