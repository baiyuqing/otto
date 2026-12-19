//! The PKCE sign-in flow and its loopback callback listener.
//!
//! The listener reads the request line off the accepted socket and writes a
//! fixed response, because the crate has no HTTP server dependency and it
//! answers exactly one path with one of four fixed bodies.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::Credentials;
use super::claims::account_id_from_id_token;
use super::oauth::{self, Endpoint};

/// The failure modes of the sign-in flow. Fieldless, so no callback query
/// value, token endpoint body, or OS error text can reach a caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LoginError {
    #[error("no loopback port available")]
    NoLoopbackPort,
    #[error("open authorization URL")]
    OpenFailed,
    #[error("callback server")]
    CallbackServer,
    #[error("authorization error")]
    Authorization,
    #[error("state mismatch on callback")]
    StateMismatch,
    #[error("callback missing authorization code")]
    MissingCode,
    #[error("chatgpt authorization code exchange failed")]
    ExchangeFailed,
    #[error("token response missing id_token")]
    MissingIdToken,
    #[error("id token has no chatgpt_account_id claim")]
    MissingAccountId,
    #[error("context canceled")]
    Cancelled,
}

/// What the flow calls to put the authorization URL in front of the user.
pub type Opener<'a> = dyn Fn(&str) -> Result<(), String> + Send + Sync + 'a;

/// The largest request head the callback listener will buffer. A browser's
/// callback request is a few hundred bytes; anything larger is not the
/// redirect this listener exists for.
const MAX_REQUEST_HEAD_BYTES: usize = 8 * 1024;

/// Runs the "Sign in with ChatGPT" OAuth PKCE flow against the production
/// endpoint. The caller persists the result.
pub async fn login(
    cancel: &CancellationToken,
    open: &Opener<'_>,
) -> Result<Credentials, LoginError> {
    login_with(
        &Endpoint::production(),
        &oauth::LOOPBACK_PORTS,
        cancel,
        open,
    )
    .await
}

/// The endpoint and the candidate ports are injected so tests can replace them.
pub(crate) async fn login_with(
    endpoint: &Endpoint,
    ports: &[u16],
    cancel: &CancellationToken,
    open: &Opener<'_>,
) -> Result<Credentials, LoginError> {
    let (listener, port) = oauth::listen_loopback(ports)
        .await
        .map_err(|_| LoginError::NoLoopbackPort)?;
    let redirect_uri = format!("http://localhost:{port}/auth/callback");

    let verifier = oauth::generate_verifier().map_err(|_| LoginError::CallbackServer)?;
    let state = oauth::random_state().map_err(|_| LoginError::CallbackServer)?;
    let authorize = oauth::authorize_url(
        endpoint,
        &redirect_uri,
        &state,
        &oauth::s256_challenge(&verifier),
    )
    .map_err(|_| LoginError::CallbackServer)?;

    open(&authorize).map_err(|_| LoginError::OpenFailed)?;

    let code = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(LoginError::Cancelled),
        result = serve_callback(&listener, &state) => result?,
    };
    drop(listener);

    if cancel.is_cancelled() {
        return Err(LoginError::Cancelled);
    }
    let client = oauth::http_client().map_err(|_| LoginError::ExchangeFailed)?;
    let token = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(LoginError::Cancelled),
        result = oauth::exchange_code(&client, endpoint, &redirect_uri, &code, &verifier) => {
            result.map_err(|()| LoginError::ExchangeFailed)?
        }
    };
    if token.id_token.is_empty() {
        return Err(LoginError::MissingIdToken);
    }
    let account_id =
        account_id_from_id_token(&token.id_token).map_err(|_| LoginError::MissingAccountId)?;
    Ok(Credentials {
        access_token: token.access_token,
        refresh_token: token.refresh_token,
        id_token: token.id_token,
        account_id,
        expiry: token.expiry,
    })
}

/// Accepts loopback connections until one requests `/auth/callback`, then
/// applies the callback checks in order: `error` parameter, then `state`
/// equality, then a non-empty `code`.
///
/// `pub(crate)`: `otto_mcp::oauth`'s login flow reuses this listener rather than
/// duplicating the callback HTTP handling.
pub async fn serve_callback(
    listener: &tokio::net::TcpListener,
    want_state: &str,
) -> Result<String, LoginError> {
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|_| LoginError::CallbackServer)?;
        let Some(target) = read_request_target(&mut stream).await else {
            let _ =
                write_browser_message(&mut stream, 400, "Sign-in failed. You can close this tab.")
                    .await;
            continue;
        };
        let Ok(url) = reqwest::Url::parse(&format!("http://localhost{target}")) else {
            let _ =
                write_browser_message(&mut stream, 400, "Sign-in failed. You can close this tab.")
                    .await;
            continue;
        };
        if url.path() != "/auth/callback" {
            // Any other path is answered with 404 and the flow keeps waiting; a
            // browser's favicon request must not end sign-in.
            let _ = write_browser_message(&mut stream, 404, "Not found.").await;
            continue;
        }
        let parameter = |name: &str| -> String {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default()
        };
        let (message, outcome) = if !parameter("error").is_empty() {
            (
                "Sign-in failed. You can close this tab.",
                Err(LoginError::Authorization),
            )
        } else if parameter("state") != want_state {
            (
                "Sign-in failed (state mismatch). You can close this tab.",
                Err(LoginError::StateMismatch),
            )
        } else if parameter("code").is_empty() {
            (
                "Sign-in failed (missing code). You can close this tab.",
                Err(LoginError::MissingCode),
            )
        } else {
            (
                "Signed in to ChatGPT. You can close this tab and return to Otto.",
                Ok(parameter("code")),
            )
        };
        let _ = write_browser_message(&mut stream, 200, message).await;
        return outcome;
    }
}

/// Reads the request line and returns its target, discarding the rest of the
/// head. Returns `None` when the head is malformed or exceeds
/// [`MAX_REQUEST_HEAD_BYTES`].
async fn read_request_target(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        if let Some(position) = buffer.windows(2).position(|window| window == b"\r\n") {
            let line = String::from_utf8(buffer[..position].to_vec()).ok()?;
            let mut fields = line.split(' ');
            let method = fields.next()?;
            let target = fields.next()?;
            if method != "GET" {
                return None;
            }
            return Some(target.to_owned());
        }
        if buffer.len() > MAX_REQUEST_HEAD_BYTES {
            return None;
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return None,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
}

/// The four messages are compile-time constants, so nothing user-controlled
/// reaches the HTML.
async fn write_browser_message(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    message: &str,
) -> std::io::Result<()> {
    let body = format!("<!doctype html><html><body><p>{message}</p></body></html>");
    let response = format!(
        "HTTP/1.1 {status} \r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claims::fake_id_token;
    use otto_faults::http::{self as testserver, json_response, redirect_response};
    use serde_json::json;

    /// Drives the callback the way a browser would, from the authorize URL the
    /// flow hands to `open`. `state` is taken from that URL unless overridden.
    fn browser(code: &'static str, state_override: Option<&'static str>) -> Box<Opener<'static>> {
        Box::new(move |authorize: &str| {
            let url = reqwest::Url::parse(authorize).map_err(|_| "parse".to_owned())?;
            let parameter = |name: &str| {
                url.query_pairs()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.into_owned())
                    .unwrap_or_default()
            };
            assert_eq!(parameter("code_challenge_method"), "S256");
            let redirect = parameter("redirect_uri");
            let state = state_override
                .map(str::to_owned)
                .unwrap_or_else(|| parameter("state"));
            tokio::spawn(async move {
                let callback = reqwest::Url::parse_with_params(
                    &redirect,
                    &[("code", code), ("state", &state)],
                )
                .unwrap();
                let _ = otto_http_transport::tls_provider::http_client()
                    .get(callback)
                    .send()
                    .await;
            });
            Ok(())
        })
    }

    #[tokio::test]
    async fn login_exchanges_the_code_and_extracts_the_account_id() {
        let id_token = fake_id_token(json!({
            "https://api.openai.com/auth": {"chatgpt_account_id": "acct-xyz"}
        }));
        let body = json!({
            "access_token": "acc",
            "refresh_token": "ref",
            "token_type": "bearer",
            "expires_in": 3600,
            "id_token": id_token,
        })
        .to_string();
        let server = testserver::spawn(move |_| json_response(&body)).await;
        let endpoint = Endpoint {
            authorize_url: "https://auth.example/authorize".to_owned(),
            token_url: format!("{}/oauth/token", server.url),
        };

        let credentials = login_with(
            &endpoint,
            &[0],
            &CancellationToken::new(),
            browser("the-code", None).as_ref(),
        )
        .await
        .unwrap();

        assert_eq!(credentials.account_id, "acct-xyz");
        assert_eq!(credentials.access_token, "acc");
        assert_eq!(credentials.refresh_token, "ref");
        assert_eq!(credentials.id_token, id_token);
        assert!(credentials.expiry > chrono::Utc::now().fixed_offset());

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let exchange = &requests[0];
        assert_eq!(exchange.target, "/oauth/token");
        assert_eq!(exchange.form("grant_type"), "authorization_code");
        assert_eq!(exchange.form("code"), "the-code");
        assert_eq!(exchange.form("client_id"), oauth::CLIENT_ID);
        assert!(!exchange.form("code_verifier").is_empty());
        assert!(
            exchange
                .form("redirect_uri")
                .starts_with("http://localhost:")
                && exchange.form("redirect_uri").ends_with("/auth/callback"),
            "{}",
            exchange.form("redirect_uri")
        );
    }

    /// The token endpoint is never reached.
    #[tokio::test]
    async fn login_rejects_a_state_mismatch_without_calling_the_token_endpoint() {
        let server = testserver::spawn(|_| json_response("{}")).await;
        let endpoint = Endpoint {
            authorize_url: "https://auth.example/authorize".to_owned(),
            token_url: server.url.clone(),
        };
        let error = login_with(
            &endpoint,
            &[0],
            &CancellationToken::new(),
            browser("x", Some("WRONG")).as_ref(),
        )
        .await
        .unwrap_err();
        assert_eq!(error, LoginError::StateMismatch);
        assert_eq!(server.count(), 0);
    }

    #[tokio::test]
    async fn login_exchange_blocks_every_redirect_status() {
        for status in [301u16, 302, 303, 307, 308] {
            let target = testserver::spawn(|_| json_response(r#"{"access_token":"leaked"}"#)).await;
            let location = target.url.clone();
            let source = testserver::spawn(move |_| redirect_response(status, &location)).await;
            let endpoint = Endpoint {
                authorize_url: "https://auth.example/authorize".to_owned(),
                token_url: source.url.clone(),
            };

            let error = login_with(
                &endpoint,
                &[0],
                &CancellationToken::new(),
                browser("the-code", None).as_ref(),
            )
            .await
            .unwrap_err();

            assert_eq!(error, LoginError::ExchangeFailed, "status {status}");
            assert_eq!(source.count(), 1, "status {status}");
            assert_eq!(target.count(), 0, "status {status}");
        }
    }

    /// An `error` parameter on the callback fails before any exchange, and a
    /// missing `code` is reported separately.
    #[tokio::test]
    async fn callback_error_and_missing_code_are_distinct_failures() {
        for (query, want) in [
            ("error=access_denied", LoginError::Authorization),
            ("code=", LoginError::MissingCode),
        ] {
            let server = testserver::spawn(|_| json_response("{}")).await;
            let endpoint = Endpoint {
                authorize_url: "https://auth.example/authorize".to_owned(),
                token_url: server.url.clone(),
            };
            let open: Box<Opener<'static>> = Box::new(move |authorize: &str| {
                let url = reqwest::Url::parse(authorize).unwrap();
                let redirect = url
                    .query_pairs()
                    .find(|(key, _)| key == "redirect_uri")
                    .map(|(_, value)| value.into_owned())
                    .unwrap();
                let state = url
                    .query_pairs()
                    .find(|(key, _)| key == "state")
                    .map(|(_, value)| value.into_owned())
                    .unwrap();
                let callback = format!("{redirect}?{query}&state={state}");
                tokio::spawn(async move {
                    let _ = otto_http_transport::tls_provider::http_client()
                        .get(&callback)
                        .send()
                        .await;
                });
                Ok(())
            });
            let error = login_with(&endpoint, &[0], &CancellationToken::new(), open.as_ref())
                .await
                .unwrap_err();
            assert_eq!(error, want, "query {query}");
            assert_eq!(server.count(), 0, "query {query}");
        }
    }

    /// A request to any other path, e.g. `/favicon.ico`, is answered with 404
    /// and sign-in continues.
    #[tokio::test]
    async fn an_unrelated_path_does_not_end_the_flow() {
        let id_token = fake_id_token(json!({"chatgpt_account_id": "acct-1"}));
        let body = json!({"access_token": "acc", "id_token": id_token}).to_string();
        let server = testserver::spawn(move |_| json_response(&body)).await;
        let endpoint = Endpoint {
            authorize_url: "https://auth.example/authorize".to_owned(),
            token_url: server.url.clone(),
        };
        let open: Box<Opener<'static>> = Box::new(|authorize: &str| {
            let url = reqwest::Url::parse(authorize).unwrap();
            let redirect = url
                .query_pairs()
                .find(|(key, _)| key == "redirect_uri")
                .map(|(_, value)| value.into_owned())
                .unwrap();
            let state = url
                .query_pairs()
                .find(|(key, _)| key == "state")
                .map(|(_, value)| value.into_owned())
                .unwrap();
            tokio::spawn(async move {
                let base = redirect.trim_end_matches("/auth/callback").to_owned();
                let noise = otto_http_transport::tls_provider::http_client()
                    .get(format!("{base}/favicon.ico"))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(noise.status(), 404);
                let _ = otto_http_transport::tls_provider::http_client()
                    .get(format!("{redirect}?code=c&state={state}"))
                    .send()
                    .await;
            });
            Ok(())
        });
        let credentials = login_with(&endpoint, &[0], &CancellationToken::new(), open.as_ref())
            .await
            .unwrap();
        assert_eq!(credentials.account_id, "acct-1");
        // No `expires_in` in the response, so the expiry stays the zero time.
        assert_eq!(credentials.expiry, super::super::go_time::zero());
    }

    /// A token response without an `id_token` cannot yield an account id, so
    /// the flow fails rather than saving unusable credentials.
    #[tokio::test]
    async fn a_response_without_an_id_token_fails() {
        let server = testserver::spawn(|_| json_response(r#"{"access_token":"acc"}"#)).await;
        let endpoint = Endpoint {
            authorize_url: "https://auth.example/authorize".to_owned(),
            token_url: server.url.clone(),
        };
        let error = login_with(
            &endpoint,
            &[0],
            &CancellationToken::new(),
            browser("c", None).as_ref(),
        )
        .await
        .unwrap_err();
        assert_eq!(error, LoginError::MissingIdToken);
    }

    /// A cancelled token ends the flow while it waits for the callback.
    #[tokio::test]
    async fn cancellation_ends_the_wait_for_the_callback() {
        let endpoint = Endpoint {
            authorize_url: "https://auth.example/authorize".to_owned(),
            token_url: "http://127.0.0.1:1/token".to_owned(),
        };
        let cancel = CancellationToken::new();
        let opener: Box<Opener<'static>> = {
            let cancel = cancel.clone();
            Box::new(move |_: &str| {
                cancel.cancel();
                Ok(())
            })
        };
        let error = login_with(&endpoint, &[0], &cancel, opener.as_ref())
            .await
            .unwrap_err();
        assert_eq!(error, LoginError::Cancelled);
    }

    /// A failing opener stops before the listener is ever contacted.
    #[tokio::test]
    async fn an_opener_failure_stops_the_flow() {
        let endpoint = Endpoint {
            authorize_url: "https://auth.example/authorize".to_owned(),
            token_url: "http://127.0.0.1:1/token".to_owned(),
        };
        let opener: Box<Opener<'static>> = Box::new(|_: &str| Err("no browser".to_owned()));
        let error = login_with(&endpoint, &[0], &CancellationToken::new(), opener.as_ref())
            .await
            .unwrap_err();
        assert_eq!(error, LoginError::OpenFailed);
    }

    /// Every error message is fixed text: no query value, endpoint body, or
    /// path can appear in one.
    #[test]
    fn login_errors_render_fixed_text() {
        assert_eq!(
            LoginError::ExchangeFailed.to_string(),
            "chatgpt authorization code exchange failed"
        );
        assert_eq!(
            LoginError::StateMismatch.to_string(),
            "state mismatch on callback"
        );
    }

    /// `login` runs the flow against the production authorize URL and the
    /// fixed `LOOPBACK_PORTS`. The opener fails, so no request leaves the
    /// machine and the result is `OpenFailed`. When another process holds
    /// both ports the flow stops earlier with `NoLoopbackPort` and the opener
    /// is not called.
    #[tokio::test]
    async fn login_uses_the_production_authorize_url_and_the_fixed_ports() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
        let recorder = std::sync::Arc::clone(&seen);
        let open: Box<Opener<'static>> = Box::new(move |url: &str| {
            *recorder.lock().unwrap() = Some(url.to_owned());
            Err("no browser in tests".to_owned())
        });
        let result = login(&CancellationToken::new(), open.as_ref()).await;
        let seen = seen.lock().unwrap().clone();
        match result {
            Err(LoginError::OpenFailed) => {
                let authorize = reqwest::Url::parse(&seen.expect("the opener was called")).unwrap();
                assert_eq!(
                    authorize.as_str().split('?').next(),
                    Some(oauth::AUTHORIZE_URL)
                );
                let redirect = authorize
                    .query_pairs()
                    .find(|(key, _)| key == "redirect_uri")
                    .map(|(_, value)| value.into_owned())
                    .unwrap();
                let allowed: Vec<String> = oauth::LOOPBACK_PORTS
                    .iter()
                    .map(|port| format!("http://localhost:{port}/auth/callback"))
                    .collect();
                assert!(allowed.contains(&redirect), "{redirect}");
            }
            Err(LoginError::NoLoopbackPort) => assert_eq!(seen, None),
            other => panic!("unexpected login result: {:?}", other.map(|_| ())),
        }
    }

    /// Starts `serve_callback` for `state` on an ephemeral loopback port.
    async fn spawn_callback_server(
        state: &'static str,
    ) -> (u16, tokio::task::JoinHandle<Result<String, LoginError>>) {
        let (listener, port) = oauth::listen_loopback(&[0]).await.unwrap();
        let task = tokio::spawn(async move { serve_callback(&listener, state).await });
        (port, task)
    }

    /// Writes `parts` on one connection with a pause before each later part,
    /// so the listener has read every earlier byte before the next part
    /// arrives, then reads the response until the listener closes.
    async fn send_in_parts(port: u16, parts: &[&[u8]]) -> String {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            stream.write_all(part).await.unwrap();
        }
        let mut response = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream.read_to_end(&mut response),
        )
        .await
        .expect("the listener answers within 5 s")
        .unwrap();
        String::from_utf8(response).unwrap()
    }

    /// The exact response `write_browser_message` produces.
    fn browser_response(status: u16, message: &str) -> String {
        let body = format!("<!doctype html><html><body><p>{message}</p></body></html>");
        format!(
            "HTTP/1.1 {status} \r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// A request line of `length` bytes for the callback path, padded with
    /// an extra query parameter, without the terminating CRLF.
    fn padded_callback_line(code: &str, state: &str, length: usize) -> String {
        let prefix = format!("GET /auth/callback?code={code}&state={state}&padding=");
        let suffix = " HTTP/1.1";
        let padding = length - prefix.len() - suffix.len();
        format!("{prefix}{}{suffix}", "a".repeat(padding))
    }

    /// A head that holds exactly `MAX_REQUEST_HEAD_BYTES` (8 KiB) bytes
    /// without a CRLF does not exceed the limit, so the listener keeps
    /// reading and accepts the request line once its CRLF arrives.
    #[tokio::test]
    async fn a_request_line_of_exactly_the_head_limit_is_accepted() {
        assert_eq!(MAX_REQUEST_HEAD_BYTES, 8192);
        let (port, task) = spawn_callback_server("the-state").await;
        let line = padded_callback_line("the-code", "the-state", MAX_REQUEST_HEAD_BYTES);
        assert_eq!(line.len(), 8192);
        let response = send_in_parts(port, &[line.as_bytes(), b"\r\n\r\n"]).await;
        assert_eq!(
            response,
            browser_response(
                200,
                "Signed in to ChatGPT. You can close this tab and return to Otto."
            )
        );
        assert_eq!(task.await.unwrap(), Ok("the-code".to_owned()));
    }

    /// A head that grows past 8 KiB without a CRLF is answered with 400 at
    /// once, even though the connection stays open, and the listener keeps
    /// waiting for the real callback. The head goes from 8191 to 8193 bytes,
    /// so it is never exactly 8192 bytes long.
    #[tokio::test]
    async fn a_head_over_the_limit_is_answered_with_400_and_the_flow_continues() {
        let (port, task) = spawn_callback_server("the-state").await;
        let line = padded_callback_line("the-code", "the-state", MAX_REQUEST_HEAD_BYTES - 1);
        let response = send_in_parts(port, &[line.as_bytes(), b"aa"]).await;
        assert_eq!(
            response,
            browser_response(400, "Sign-in failed. You can close this tab.")
        );
        assert!(!task.is_finished());

        let response = send_in_parts(
            port,
            &[b"GET /auth/callback?code=code-2&state=the-state HTTP/1.1\r\n\r\n"],
        )
        .await;
        assert_eq!(
            response,
            browser_response(
                200,
                "Signed in to ChatGPT. You can close this tab and return to Otto."
            )
        );
        assert_eq!(task.await.unwrap(), Ok("code-2".to_owned()));
    }
}
