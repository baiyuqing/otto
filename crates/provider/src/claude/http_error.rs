//! Recognize only allowlisted Anthropic HTTP error fields, not free-form text.

use otto_core::diagnostics::{HttpErrorBody, HttpFailure};
use serde_json::Value;

pub(super) fn classify(status: u16, result: Result<&[u8], HttpErrorBody>) -> HttpFailure {
    let mut failure = HttpFailure {
        status,
        body: HttpErrorBody::UnclassifiedJson,
        error_type: None,
        code: None,
        param: None,
        remote_compaction: false,
    };
    let bytes = match result {
        Err(state) => {
            failure.body = state;
            return failure;
        }
        Ok([]) => {
            failure.body = HttpErrorBody::Empty;
            return failure;
        }
        Ok(bytes) => bytes,
    };
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        failure.body = HttpErrorBody::InvalidJson;
        return failure;
    };
    failure.error_type = match value.pointer("/error/type").and_then(Value::as_str) {
        Some("invalid_request_error") => Some("invalid_request_error"),
        Some("authentication_error") => Some("authentication_error"),
        Some("billing_error") => Some("billing_error"),
        Some("permission_error") => Some("permission_error"),
        Some("not_found_error") => Some("not_found_error"),
        Some("rate_limit_error") => Some("rate_limit_error"),
        Some("timeout_error") => Some("timeout_error"),
        Some("api_error") => Some("api_error"),
        Some("overloaded_error") => Some("overloaded_error"),
        Some("conflict_error") => Some("conflict_error"),
        Some("request_too_large") => Some("request_too_large"),
        _ => None,
    };
    // Claude Messages exposes specific causes under error.details.error_code.
    // Keep the allowlist focused on errors actionable from a model request.
    failure.code = match value
        .pointer("/error/details/error_code")
        .and_then(Value::as_str)
    {
        Some("enforced_spend_limit_reached") => Some("enforced_spend_limit_reached"),
        Some("contract_spend_limit_reached") => Some("contract_spend_limit_reached"),
        Some("ramp_limit_exceeded") => Some("ramp_limit_exceeded"),
        Some("linked_billing_required") => Some("linked_billing_required"),
        Some("linked_organization_billing_unavailable") => {
            Some("linked_organization_billing_unavailable")
        }
        Some("linked_organization_spend_limit_reached") => {
            Some("linked_organization_spend_limit_reached")
        }
        Some("organization_on_hold") => Some("organization_on_hold"),
        _ => None,
    };
    if failure.error_type.is_some() || failure.code.is_some() {
        failure.body = HttpErrorBody::Classified;
    }
    failure
}
