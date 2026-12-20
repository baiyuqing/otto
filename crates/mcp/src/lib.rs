//! Model Context Protocol (MCP) client: tools exposed by external servers.
//!
//! This crate owns the
//! JSON-RPC codec ([`jsonrpc`]), the two transports ([`stdio`], [`http`]),
//! the OAuth 2.1 flow for HTTP servers ([`oauth`]), and the per-server
//! [`client::Client`] that negotiates the protocol era and serves
//! `tools/list` and `tools/call`. The `Tool` adapter that presents one MCP
//! tool to the model lives in `crate::tool`.
//!
//! Ownership: every server's client is created once per session by the first
//! runner build that connects MCP, shared by `Arc` between the tools of every
//! runner of that session, and shut down by [`Servers::close`], called when the
//! session ends: in the background from `SharedSession::close` (`/new`,
//! `/load`) or awaited from `SharedSession::close_resources` (process exit).
//! A runner swap (`/model`, profile switch) does not close it.
//! The first caller starts a detached cleanup owner; every caller waits for
//! that same completion, so cancellation of a waiter cannot lose the clients.
//! Concurrency: [`ToolServer::call`] takes `&self` and
//! may run concurrently; each transport serializes its own writes.
//! Cancellation: a cancelled token explicitly races the in-flight call and
//! starts the runtime-configured cooperative grace used alongside
//! `call_timeout_secs`; caller-triggered termination still reports [`CallError::Cancelled`]. HTTP
//! then drops only that request future; stdio atomically enters stopping,
//! rejects new calls, closes its process group once, and reports collateral
//! pending calls as [`CallError::Interrupted`]. Errors: every failure is reported in band to
//! the model as an error `ToolResult`; nothing here returns a `Result` to
//! the agent loop. Security: tool names, descriptions, schemas and results
//! are untrusted server data and are capped and redacted by the adapter.

static CLIENT_VERSION: OnceLock<&'static str> = OnceLock::new();

/// Sets the application version that every client reports to servers as
/// `clientInfo.version`. The composition root calls it with the build version
/// (`X.Y.Z+<commit>`) before it connects a server. The first call wins and
/// later calls are ignored. Without a call, clients report this crate's
/// package version.
pub fn set_client_version(version: &'static str) {
    let _ = CLIENT_VERSION.set(version);
}

/// The `clientInfo.version` sent to servers.
pub(crate) fn client_version() -> &'static str {
    CLIENT_VERSION
        .get()
        .copied()
        .unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub mod client;
pub mod http;
pub mod jsonrpc;
pub mod oauth;
pub mod stdio;
pub mod tool;
pub mod wire_status;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

/// Default cooperative cancellation grace retained by compatibility constructors.
pub const DEFAULT_CANCELLATION_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// The protocol era a server negotiated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Era {
    /// `initialize` handshake; the value is the version the server answered.
    Legacy(String),
    /// 2026-07-28 stateless framing with per-request `_meta`.
    Modern,
}

/// The modern protocol version this client sends.
pub const MODERN_VERSION: &str = "2026-07-28";
/// The legacy protocol version this client offers in `initialize`.
pub const LEGACY_VERSION: &str = "2025-11-25";

/// One tool as advertised by `tools/list`. Untrusted server data.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, rename = "inputSchema")]
    pub input_schema: Option<Value>,
}

/// One `content` block of a `tools/call` result. Binary payloads keep only
/// their length: `ToolResult` is text-only and the base64 is never stored.
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        mime_type: String,
        data_len: usize,
    },
    Audio {
        mime_type: String,
        data_len: usize,
    },
    ResourceLink {
        uri: String,
        name: String,
        title: Option<String>,
    },
    Resource {
        uri: String,
        mime_type: Option<String>,
        text: Option<String>,
        blob_len: usize,
    },
}

/// A decoded `tools/call` result.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallOutcome {
    pub content: Vec<ContentBlock>,
    pub structured_content: Option<Value>,
    pub is_error: bool,
}

/// Why a call did not produce a [`CallOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// A JSON-RPC error response from the server.
    #[error("{code} {message}")]
    Rpc { code: i64, message: String },
    /// The transport failed: child exited, connection refused, HTTP 5xx,
    /// malformed frame. The text is safe to show and never contains a secret.
    #[error("{0}")]
    Transport(String),
    #[error("timed out")]
    Timeout,
    #[error("context canceled")]
    Cancelled,
    /// The shared stdio server was stopped because another request could not
    /// be cancelled within its grace period; this call may have taken effect.
    #[error("interrupted while stopping mcp server")]
    Interrupted,
    /// The client has begun stopping, so this request was never dispatched.
    #[error("mcp server is stopping")]
    Stopping,
    /// A package guard rejected the call before any request was dispatched.
    #[error("plugin execution authorization was revoked or package content changed")]
    PluginUnauthorized,
    /// An HTTP server rejected or lacks a bearer token; the user must run
    /// `otto mcp login <server>`.
    #[error("authorization required; run 'otto mcp login <server>'")]
    NeedsLogin,
}

/// The seam between a tool adapter and one server. Implemented by
/// [`client::Client`]; tests substitute a fake.
#[async_trait::async_trait]
pub trait ToolServer: Send + Sync {
    /// The configured server name (the `<server>` in `mcp__<server>__<tool>`).
    fn name(&self) -> &str;
    /// Calls `tool` with `arguments` (a JSON object).
    async fn call(
        &self,
        tool: &str,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Result<CallOutcome, CallError>;
}

/// Where an HTTP transport gets its bearer token. Implemented by the OAuth
/// token store in [`oauth`]; a server with `auth = "none"` has no source.
#[async_trait::async_trait]
pub trait BearerSource: Send + Sync {
    /// The current access token, refreshed first when it is expired or
    /// expiring within 60 s. `Err(NeedsLogin)` when there is no usable token.
    async fn bearer(&self, cancel: &CancellationToken) -> Result<String, CallError>;
    /// Called after a 401 with `rejected`, the token `bearer` returned.
    /// Refreshes once, unless the stored token already differs from
    /// `rejected` (another task refreshed it), and returns the current
    /// token or `Err(NeedsLogin)`.
    async fn refresh(
        &self,
        rejected: &str,
        cancel: &CancellationToken,
    ) -> Result<String, CallError>;
    /// Secrets to redact from results and logs: the current access and
    /// refresh tokens.
    fn secrets(&self) -> Vec<String>;
}

/// One transport-level request or notification, era already decided.
#[derive(Debug, Clone, PartialEq)]
pub struct Outbound {
    pub method: String,
    pub params: Value,
    /// `None` while the era is still being probed.
    pub era: Option<Era>,
}

/// One JSON-RPC transport. Two implementations: [`stdio::StdioTransport`]
/// and `http::HttpTransport`.
#[async_trait::async_trait]
pub trait Transport: Send + Sync {
    /// Sends a request and waits for its response. `Ok(Err(..))` is a JSON-RPC
    /// error from the server; `Err(..)` is a transport failure.
    async fn request(
        &self,
        outbound: Outbound,
        cancel: &CancellationToken,
    ) -> Result<Result<Value, jsonrpc::RpcError>, CallError>;
    /// Sends a notification; no response is expected.
    async fn notify(&self, outbound: Outbound) -> Result<(), CallError>;
    /// Whether a request that ignores cancellation requires stopping the
    /// whole shared server. Stdio overrides this; HTTP abandons only its one
    /// independent request future.
    fn timeout_stops_server(&self) -> bool {
        false
    }
    /// Releases the transport: closes the child or drops the connection.
    async fn close(&self);
}

/// The state of one configured server, as `/mcp` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    Connected { tools: usize },
    Connecting,
    Disabled,
    NeedsLogin,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatus {
    pub name: String,
    /// `"stdio"` or `"http"`.
    pub transport: &'static str,
    pub era: Option<Era>,
    pub state: ServerState,
}

#[derive(Default)]
struct CloseCompletion {
    started: AtomicBool,
    done: AtomicBool,
    changed: Notify,
}

/// The connected servers of one session: their status rows for `/mcp` and the
/// handles `SharedSession::close`/`SharedSession::close_resources` shut down.
#[derive(Default)]
pub struct Servers {
    status: Mutex<Vec<ServerStatus>>,
    clients: Mutex<Vec<Arc<client::Client>>>,
    close: Arc<CloseCompletion>,
}

impl Servers {
    pub fn push(&self, status: ServerStatus, client: Option<Arc<client::Client>>) {
        self.status.lock().expect("mcp status lock").push(status);
        if let Some(client) = client {
            self.clients.lock().expect("mcp client lock").push(client);
        }
    }

    /// Status rows in configuration order.
    pub fn status(&self) -> Vec<ServerStatus> {
        self.status.lock().expect("mcp status lock").clone()
    }

    /// Records a guard-triggered disconnect for one logical server identity.
    pub fn mark_failed(&self, name: &str, reason: &str) {
        if let Some(status) = self
            .status
            .lock()
            .expect("mcp status lock")
            .iter_mut()
            .find(|s| s.name == name)
        {
            status.state = ServerState::Failed(reason.into());
        }
    }

    /// Shuts every client down. Idempotent. Cleanup is owned by a detached
    /// task, while every caller waits for its shared completion.
    pub async fn close(&self) {
        if self
            .close
            .started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let clients = std::mem::take(&mut *self.clients.lock().expect("mcp client lock"));
            let close = self.close.clone();
            tokio::spawn(async move {
                for client in clients {
                    client.close().await;
                }
                close.done.store(true, Ordering::Release);
                close.changed.notify_waiters();
            });
        }
        wait_for_close(&self.close).await;
    }
}

async fn wait_for_close(close: &CloseCompletion) {
    while !close.done.load(Ordering::Acquire) {
        let notified = close.changed.notified();
        if close.done.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }
}

/// Closes `servers` when project executable trust is revoked or changes. The
/// check runs every 500 ms until the servers are dropped or closed.
pub fn watch_project_trust(guard: &otto_tool::project_guard::Guard, servers: &Arc<Servers>) {
    let weak = Arc::downgrade(servers);
    let guard = guard.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let Some(servers) = weak.upgrade() else {
                break;
            };
            if !guard.valid() {
                servers.close().await;
                break;
            }
        }
    });
}

/// Test fakes for building a real, connected [`client::Client`] without a
/// live server. `pub(crate)` (not `#[cfg(test)] mod tests`-private) so
/// `runtime::builder`'s close-ordering regression test can reuse it
/// instead of duplicating a second copy of [`FakeTransport`].
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::{CallError, Outbound, Transport, client, jsonrpc};

    /// A transport that answers just enough of the modern handshake
    /// (`server/discover`, empty `tools/list`) for [`client::Client::connect`]
    /// to succeed, and records whether it was closed.
    pub(crate) struct FakeTransport {
        pub(crate) closed: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl Transport for FakeTransport {
        async fn request(
            &self,
            outbound: Outbound,
            _cancel: &CancellationToken,
        ) -> Result<Result<serde_json::Value, jsonrpc::RpcError>, CallError> {
            match outbound.method.as_str() {
                "tools/list" => Ok(Ok(json!({"tools": []}))),
                _ => Ok(Ok(json!({}))),
            }
        }

        async fn notify(&self, _outbound: Outbound) -> Result<(), CallError> {
            Ok(())
        }

        async fn close(&self) {
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    /// A real, connected client backed by [`FakeTransport`], for tests that
    /// need to observe [`super::Servers::close`]'s behavior without a live
    /// server. `closed` flips to `true` once the returned client is closed.
    pub async fn connected_client(name: &str, closed: Arc<AtomicBool>) -> client::Client {
        let transport = FakeTransport { closed };
        let cancel = CancellationToken::new();
        client::Client::connect(
            name.to_string(),
            Box::new(transport),
            std::time::Duration::from_secs(5),
            std::time::Duration::from_secs(5),
            &cancel,
        )
        .await
        .expect("connect")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::sync::Notify;

    use super::test_support::connected_client;
    use super::*;

    #[tokio::test]
    async fn aborted_first_close_waiter_does_not_lose_cleanup_owner() {
        let closed = Arc::new(AtomicBool::new(false));
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let client = client::Client::connect(
            "fake".to_string(),
            Box::new(BlockingCloseTransport {
                closed: closed.clone(),
                entered: entered.clone(),
                release: release.clone(),
            }),
            std::time::Duration::from_secs(5),
            std::time::Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .await
        .expect("connect");
        let servers = Arc::new(Servers::default());
        servers.push(
            ServerStatus {
                name: "fake".to_string(),
                transport: "stdio",
                era: Some(Era::Modern),
                state: ServerState::Connected { tools: 0 },
            },
            Some(Arc::new(client)),
        );

        let first = {
            let servers = servers.clone();
            tokio::spawn(async move { servers.close().await })
        };
        entered.notified().await;
        first.abort();
        let second = {
            let servers = servers.clone();
            tokio::spawn(async move { servers.close().await })
        };
        tokio::task::yield_now().await;
        assert!(!second.is_finished());
        assert!(!closed.load(Ordering::SeqCst));

        release.notify_one();
        second.await.expect("second waiter");
        assert!(closed.load(Ordering::SeqCst));
    }

    struct BlockingCloseTransport {
        closed: Arc<AtomicBool>,
        entered: Arc<Notify>,
        release: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl Transport for BlockingCloseTransport {
        async fn request(
            &self,
            outbound: Outbound,
            _cancel: &CancellationToken,
        ) -> Result<Result<Value, jsonrpc::RpcError>, CallError> {
            match outbound.method.as_str() {
                "tools/list" => Ok(Ok(serde_json::json!({"tools": []}))),
                _ => Ok(Ok(serde_json::json!({}))),
            }
        }

        async fn notify(&self, _outbound: Outbound) -> Result<(), CallError> {
            Ok(())
        }

        async fn close(&self) {
            self.entered.notify_one();
            self.release.notified().await;
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn close_waits_for_every_connected_client_to_close() {
        let closed = Arc::new(AtomicBool::new(false));
        let client = connected_client("fake", Arc::clone(&closed)).await;

        let servers = Servers::default();
        servers.push(
            ServerStatus {
                name: "fake".to_string(),
                transport: "stdio",
                era: Some(Era::Modern),
                state: ServerState::Connected { tools: 0 },
            },
            Some(Arc::new(client)),
        );

        servers.close().await;

        assert!(closed.load(Ordering::SeqCst), "close was not awaited");
    }
}

#[cfg(test)]
mod lib_tests;
