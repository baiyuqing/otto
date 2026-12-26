//! Invocation-local authenticated tunnel proxy. Never forward the handshake,
//! resolve denied names, or expose transport or protocol details in errors.

use std::fmt::Write;
use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{BufReader, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

use super::NetworkPolicy;
use crate::Denial;
use protocol::{Reply, Request};

mod protocol;
mod upstream;

const MAX_CONNECTIONS: usize = 32;
const MAX_DENIALS: usize = 20;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TUNNEL_LIFETIME: Duration = Duration::from_secs(15 * 60);

pub(crate) struct Proxy {
    port: u16,
    state: Arc<State>,
    server: JoinHandle<()>,
}

struct State {
    policy: NetworkPolicy,
    grant: Option<String>,
    token: String,
    denials: Mutex<Vec<Denial>>,
    failures: Mutex<Vec<Failure>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    DnsResolutionFailed,
    NonPublicAddress,
    UnverifiedTunnel,
    UpstreamConnectFailed,
    UpstreamTimeout,
}

impl Failure {
    fn code(self) -> &'static str {
        match self {
            Self::DnsResolutionFailed => "dns_resolution_failed",
            Self::NonPublicAddress => "non_public_address",
            Self::UnverifiedTunnel => "unverified_tunnel",
            Self::UpstreamConnectFailed => "upstream_connect_failed",
            Self::UpstreamTimeout => "upstream_timeout",
        }
    }
}

impl Proxy {
    pub(crate) async fn start(policy: NetworkPolicy, grant: Option<String>) -> io::Result<Self> {
        Self::listen(policy, grant, upstream::connect).await
    }

    async fn listen<F>(
        policy: NetworkPolicy,
        grant: Option<String>,
        connect: impl Fn(String, u16) -> F + Send + Sync + 'static,
    ) -> io::Result<Self>
    where
        F: Future<Output = Result<TcpStream, Failure>> + Send,
    {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| io::ErrorKind::Other)?;
        let mut token = String::with_capacity(64);
        for byte in bytes {
            write!(token, "{byte:02x}").map_err(|_| io::ErrorKind::Other)?;
        }
        let state = Arc::new(State {
            policy,
            grant,
            token,
            denials: Mutex::new(Vec::new()),
            failures: Mutex::new(Vec::new()),
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let shared = state.clone();
        let connect = Arc::new(connect);
        let server = tokio::spawn(async move {
            // The JoinSet owns every handshake and tunnel. Bound completed
            // tasks as well as live ones, and never detach on cancellation.
            let mut jobs = JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _ = jobs.join_next(), if !jobs.is_empty() => (),
                    accepted = listener.accept(), if jobs.len() < MAX_CONNECTIONS => {
                        let Ok((client, _)) = accepted else { break };
                        let state = shared.clone();
                        let connect = connect.clone();
                        jobs.spawn(async move {
                            let mut client = BufReader::new(client);
                            let Ok(Ok(request)) = timeout(
                                HANDSHAKE_TIMEOUT, protocol::read(&mut client, &state.token),
                            ).await else { return };
                            if !state.permits(&request) {
                                let _ = request.protocol.reply(&mut client, Reply::Denied).await;
                                return;
                            }
                            let dial = connect(request.host, request.port);
                            let result = timeout(CONNECT_TIMEOUT, dial)
                                .await
                                .unwrap_or(Err(Failure::UpstreamTimeout));
                            let mut remote = match result {
                                Ok(remote) => remote,
                                Err(failure) => {
                                    state.record_failure(failure);
                                    let _ = request.protocol.reply(&mut client, Reply::Failed).await;
                                    return;
                                }
                            };
                            if request.protocol.reply(&mut client, Reply::Connected).await.is_ok() {
                                // Keep buffered bytes after the handshake, including a pipelined ClientHello.
                                let _ = timeout(TUNNEL_LIFETIME, copy_bidirectional(&mut client, &mut remote)).await;
                            }
                        });
                    }
                }
            }
        });
        Ok(Self {
            port,
            state,
            server,
        })
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn token(&self) -> &str {
        &self.state.token
    }

    pub(crate) fn failure_codes(&self) -> Vec<&'static str> {
        self.state
            .failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|failure| failure.code())
            .collect()
    }

    pub(crate) fn denials(&self) -> Vec<Denial> {
        self.state
            .denials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl State {
    fn record_failure(&self, failure: Failure) {
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        if !failures.contains(&failure) {
            failures.push(failure);
        }
    }

    fn permits(&self, request: &Request) -> bool {
        if self
            .policy
            .permits(&request.host, request.port, self.grant.as_deref())
        {
            return true;
        }
        let mut denials = self.denials.lock().unwrap_or_else(PoisonError::into_inner);
        let target = format!("{}:{}", request.host, request.port);
        if denials.len() < MAX_DENIALS && !denials.iter().any(|d| d.target == target) {
            denials.push(Denial {
                operation: "network-proxy".into(),
                target,
            });
        }
        false
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[cfg(test)]
mod tests;
