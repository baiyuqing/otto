//! Bounded, content-free classification of a ChatGPT HTTP error body.

use futures_util::TryStreamExt;
use otto_core::diagnostics::{HttpErrorBody, HttpFailure};
use otto_core::operation::OperationControl;
use otto_core::provider::{ProviderError, Request};

use super::await_control;

const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;

pub(super) struct ErrorDetails {
    pub(super) policy_capacity: bool,
    body: HttpErrorBody,
    code: Option<&'static str>,
    param: Option<&'static str>,
}

impl ErrorDetails {
    fn without_fields(body: HttpErrorBody) -> Self {
        Self {
            policy_capacity: false,
            body,
            code: None,
            param: None,
        }
    }

    pub(super) fn parse(body: &[u8]) -> Self {
        if body.is_empty() {
            return Self::without_fields(HttpErrorBody::Empty);
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
            return Self::without_fields(HttpErrorBody::InvalidJson);
        };
        // Only local constants can leave the transport, never backend strings.
        let field = |name| {
            [&value["error"], &value["detail"], &value]
                .into_iter()
                .find_map(|object| object.get(name).and_then(|v| v.as_str()))
        };
        // Keep the existing retry/settlement classification independent of what we display.
        let policy_capacity = [&value["error"], &value].iter().any(|object| {
            object.get("code").and_then(|v| v.as_str()) == Some("policy_capacity_unavailable")
        });
        let code = match field("code") {
            Some("policy_capacity_unavailable") => Some("policy_capacity_unavailable"),
            Some("unsupported_value") => Some("unsupported_value"),
            Some("unsupported_parameter") => Some("unsupported_parameter"),
            Some("invalid_value") => Some("invalid_value"),
            Some("invalid_type") => Some("invalid_type"),
            Some("missing_required_parameter") => Some("missing_required_parameter"),
            Some("context_length_exceeded") => Some("context_length_exceeded"),
            Some("model_not_found") => Some("model_not_found"),
            Some("model_not_supported") => Some("model_not_supported"),
            Some("permission_denied") => Some("permission_denied"),
            Some("insufficient_quota") => Some("insufficient_quota"),
            Some("rate_limit_exceeded") => Some("rate_limit_exceeded"),
            _ => None,
        };
        let param = match field("param") {
            Some("input") => Some("input"),
            Some("model") => Some("model"),
            Some("compaction_trigger") => Some("compaction_trigger"),
            Some("context_management") => Some("context_management"),
            Some(path)
                if path
                    .strip_prefix("input[")
                    .and_then(|p| p.strip_suffix("].type"))
                    .is_some_and(|index| {
                        !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
                    }) =>
            {
                Some("input[].type")
            }
            _ => None,
        };
        let body = if code.is_some() || param.is_some() {
            HttpErrorBody::Classified
        } else {
            HttpErrorBody::UnclassifiedJson
        };
        Self {
            policy_capacity,
            body,
            code,
            param,
        }
    }

    pub(super) fn failure(&self, request: &Request, status: u16) -> HttpFailure {
        HttpFailure {
            status,
            body: self.body,
            error_type: None,
            code: self.code,
            param: self.param,
            remote_compaction: request.request_remote_compaction,
        }
    }
}

pub(super) fn describe(failure: HttpFailure, model: &str) -> String {
    let request = if failure.remote_compaction {
        "remote compaction"
    } else {
        "completion"
    };
    crate::http_error::describe(
        "chatgpt responses",
        request,
        model,
        MAX_ERROR_BODY_BYTES,
        failure,
    )
}

pub(super) async fn read(
    response: reqwest::Response,
    control: &dyn OperationControl,
) -> Result<ErrorDetails, ProviderError> {
    if response
        .content_length()
        .is_some_and(|len| len > MAX_ERROR_BODY_BYTES as u64)
    {
        return Ok(ErrorDetails::without_fields(HttpErrorBody::TooLarge));
    }
    let mut body = Vec::new();
    let mut stream = Box::pin(response.bytes_stream());
    loop {
        match await_control(control, stream.try_next()).await {
            Ok(Ok(Some(chunk))) => {
                if body.len().saturating_add(chunk.len()) > MAX_ERROR_BODY_BYTES {
                    return Ok(ErrorDetails::without_fields(HttpErrorBody::TooLarge));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(Ok(None)) => return Ok(ErrorDetails::parse(&body)),
            Ok(Err(_)) => return Ok(ErrorDetails::without_fields(HttpErrorBody::Unreadable)),
            Err(error) => return Err(error),
        }
    }
}
