//! Helpers shared by the provider tests that run against a
//! loopback HTTP origin on [`otto_faults::http`].

use std::time::Duration;

use otto_config::endpoint::TrustedEndpoint;
use otto_core::model::OperationStopReason;
use otto_core::operation::OperationControl;
use otto_faults::http;
use tokio_util::sync::CancellationToken;

/// Starts a loopback origin server on `otto_faults::http`.
///
/// `handler` receives the request head as text and the request body, and
/// returns the raw response bytes. An empty return closes the connection
/// without a response, which is how the tests produce a transport error.
pub async fn spawn_server<H>(handler: H) -> http::Server
where
    H: Fn(&str, &[u8]) -> Vec<u8> + Send + Sync + 'static,
{
    http::spawn(move |request| handler(&request.head, request.body.as_bytes())).await
}

/// Serializes a complete response with a `Content-Length` body.
pub fn http_response(status: u16, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} Status\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    out.into_bytes()
}

/// Authorizes the origin of `base_url` for `provider`. Mock endpoints receive
/// explicit test-owned origin grants, never production bypasses. `None` when
/// the URL does not authorize, so the caller can build an unauthorized client.
pub fn authorize_origin(base_url: &str, provider: &str) -> Option<TrustedEndpoint> {
    let origin = url::Url::parse(base_url)
        .ok()
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_default();
    TrustedEndpoint::authorize(
        base_url,
        provider,
        std::slice::from_ref(&origin),
        std::slice::from_ref(&origin),
    )
    .ok()
}

/// An operation control that has already stopped for its deadline.
pub struct StoppedControl {
    token: CancellationToken,
    reason: OperationStopReason,
}

impl StoppedControl {
    pub fn deadline() -> Self {
        let token = CancellationToken::new();
        token.cancel();
        Self {
            token,
            reason: OperationStopReason::Deadline,
        }
    }
}

impl OperationControl for StoppedControl {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }

    fn remaining(&self) -> Option<Duration> {
        Some(Duration::ZERO)
    }

    fn stop_reason(&self) -> Option<OperationStopReason> {
        Some(self.reason)
    }
}

/// An operation control with an optional absolute deadline and a stop state
/// the test sets through [`TimedControl::stop`]. It has the semantics of
/// `otto_runtime::deadline::Control` that the provider retry policy reads: the
/// first stop reason wins and cancels the token, and an expired deadline
/// becomes `OperationStopReason::Deadline` at admission.
pub struct TimedControl {
    deadline: Option<tokio::time::Instant>,
    token: CancellationToken,
    stop_reason: std::sync::Mutex<Option<OperationStopReason>>,
}

impl TimedControl {
    /// A control whose deadline is `after` from now, or none.
    pub fn new(after: Option<Duration>) -> Self {
        Self {
            deadline: after.map(|duration| tokio::time::Instant::now() + duration),
            token: CancellationToken::new(),
            stop_reason: std::sync::Mutex::new(None),
        }
    }

    /// Records the first stop reason and interrupts in-flight work.
    pub fn stop(&self, reason: OperationStopReason) {
        let mut current = self.stop_reason.lock().expect("operation stop reason");
        if current.is_none() {
            *current = Some(reason);
            self.token.cancel();
        }
    }
}

impl OperationControl for TimedControl {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }

    fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(tokio::time::Instant::now()))
    }

    fn stop_reason(&self) -> Option<OperationStopReason> {
        *self.stop_reason.lock().expect("operation stop reason")
    }

    fn admission_stop_reason(&self) -> Option<OperationStopReason> {
        if self.remaining() == Some(Duration::ZERO) {
            self.stop(OperationStopReason::Deadline);
        }
        self.stop_reason()
    }
}
