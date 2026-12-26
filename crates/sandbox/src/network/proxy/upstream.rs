//! Validate the entire answer before direct dialing or explicit delegation.

mod relay;

use std::net::{SocketAddr, ToSocketAddrs};

use otto_http_transport::destination::{public_ip, resolve_tunnel, synthetic};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;

use super::Failure;

// A timed-out system resolver call may still be running. Keep its permit in
// the blocking job, across invocations, until the call actually returns.
static RESOLVERS: Semaphore = Semaphore::const_new(16);
const MAX_ANSWERS: usize = 64;

pub(super) async fn connect(host: String, port: u16) -> Result<TcpStream, Failure> {
    connect_with(
        host,
        port,
        lookup,
        |host, port, addresses| async move {
            if let Some(stream) = relay::connect(&host, &addresses).await? {
                return Ok(Route::Relay(stream));
            }
            resolve_tunnel(&host, port, &addresses)
                .await
                .map(Route::Public)
                .ok_or(Failure::UnverifiedTunnel)
        },
        |addresses| async move {
            TcpStream::connect(addresses.as_slice())
                .await
                .map_err(|_| Failure::UpstreamConnectFailed)
        },
    )
    .await
}

pub(super) enum Route {
    Relay(TcpStream),
    Public(Vec<SocketAddr>),
}

async fn lookup(name: String, port: u16) -> Result<Vec<SocketAddr>, Failure> {
    let permit = RESOLVERS
        .acquire()
        .await
        .map_err(|_| Failure::DnsResolutionFailed)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let answers = (name.as_str(), port)
            .to_socket_addrs()
            .map_err(|_| Failure::DnsResolutionFailed)?;
        // Retain one extra answer so oversized responses are rejected, not truncated.
        Ok(answers.take(MAX_ANSWERS + 1).collect())
    })
    .await
    .map_err(|_| Failure::DnsResolutionFailed)?
}

pub(super) async fn connect_with<Lookup, Verify, Dial>(
    host: String,
    port: u16,
    lookup: impl FnOnce(String, u16) -> Lookup,
    verify: impl FnOnce(String, u16, Vec<SocketAddr>) -> Verify,
    dial: impl FnOnce(Vec<SocketAddr>) -> Dial,
) -> Result<TcpStream, Failure>
where
    Lookup: Future<Output = Result<Vec<SocketAddr>, Failure>> + Send,
    Verify: Future<Output = Result<Route, Failure>> + Send,
    Dial: Future<Output = Result<TcpStream, Failure>> + Send,
{
    // An absolute DNS name prevents local search-domain expansion. Only the
    // system lookup sees the trailing dot; verification uses the policy host.
    let addresses = lookup(format!("{host}."), port).await?;
    if addresses.is_empty() {
        return Err(Failure::DnsResolutionFailed);
    }
    if !valid_addresses(&addresses, port) {
        return Err(Failure::NonPublicAddress);
    }
    if addresses.iter().all(|address| public_ip(address.ip())) {
        return dial(addresses).await;
    }
    if !addresses.iter().all(|address| synthetic(address.ip())) {
        return Err(Failure::NonPublicAddress);
    }
    let verified = match verify(host, port, addresses).await? {
        Route::Relay(stream) => return Ok(stream),
        Route::Public(verified) => verified,
    };
    if !valid_addresses(&verified, port) || !verified.iter().all(|address| public_ip(address.ip()))
    {
        return Err(Failure::NonPublicAddress);
    }
    dial(verified).await
}

fn valid_addresses(addresses: &[SocketAddr], port: u16) -> bool {
    !addresses.is_empty()
        && addresses.len() <= MAX_ANSWERS
        && addresses.iter().all(|address| {
            address.port() == port && !matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0)
        })
}

#[cfg(test)]
mod tests;
