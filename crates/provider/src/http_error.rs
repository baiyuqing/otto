//! Shared rendering for allowlisted provider HTTP failure metadata.

use std::fmt::Write as _;

use otto_core::diagnostics::{HttpErrorBody, HttpFailure};

pub(crate) fn describe(
    provider: &str,
    request: &str,
    model: &str,
    max_body_bytes: usize,
    failure: HttpFailure,
) -> String {
    let mut message = format!("{provider} HTTP {}", failure.status);
    if !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
    {
        let _ = write!(message, "; model={model}");
    }
    let _ = write!(message, "; request={request}");
    for (label, value) in [
        ("type", failure.error_type),
        ("code", failure.code),
        ("param", failure.param),
    ] {
        if let Some(value) = value {
            let _ = write!(message, "; {label}={value}");
        }
    }
    let note = match failure.body {
        HttpErrorBody::Classified if failure.code.is_some() || failure.error_type.is_some() => {
            return message;
        }
        HttpErrorBody::Classified => "no recognized error code",
        HttpErrorBody::UnclassifiedJson => "no recognized error details in JSON",
        HttpErrorBody::Empty => "empty response body",
        HttpErrorBody::InvalidJson => "response body is not valid JSON",
        HttpErrorBody::TooLarge => {
            let _ = write!(
                message,
                "; response body exceeds {} KiB",
                max_body_bytes / 1024
            );
            return message;
        }
        HttpErrorBody::Unreadable => "could not read response body",
        HttpErrorBody::Unavailable => "error body unavailable",
    };
    let _ = write!(message, "; {note}");
    message
}
