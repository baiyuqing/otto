//! Resolve once, validate the complete answer, and dial only numeric endpoints.

use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

use tokio::net::TcpStream;
use tokio::sync::Semaphore;

// A timed-out system resolver call may still be running. Keep its permit in
// the blocking job, across invocations, until the call actually returns.
static RESOLVERS: Semaphore = Semaphore::const_new(16);
const MAX_ANSWERS: usize = 64;

pub(super) async fn connect(host: String, port: u16) -> io::Result<TcpStream> {
    let permit = RESOLVERS
        .acquire()
        .await
        .map_err(|_| io::ErrorKind::Other)?;
    let addresses = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        // An absolute DNS name prevents local search-domain expansion.
        let name = format!("{host}.");
        let answers = (name.as_str(), port).to_socket_addrs().ok()?;
        validate(answers, port)
    })
    .await
    .ok()
    .flatten()
    .ok_or(io::ErrorKind::PermissionDenied)?;
    TcpStream::connect(addresses.as_slice()).await
}

fn validate(answers: impl IntoIterator<Item = SocketAddr>, port: u16) -> Option<Vec<SocketAddr>> {
    let mut addresses = Vec::new();
    for address in answers {
        if addresses.len() == MAX_ANSWERS
            || address.port() != port
            || matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0)
            || !public(address.ip())
        {
            return None;
        }
        addresses.push(address);
    }
    (!addresses.is_empty()).then_some(addresses)
}

// Conservative subset of global unicast. Deny whole special-purpose ranges
// even where the IANA registries have narrower anycast exceptions.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(
                    ip.octets(),
                    [0 | 224.., ..] // this network, multicast, reserved, broadcast
                        | [100, 64..=127, ..] // shared address space
                        | [168, 63, 129, 16] // Azure host services
                        | [192, 0, 0, _] // protocol assignments
                        | [192, 88, 99, _] // deprecated 6to4 relay
                        | [198, 18..=19, ..] // benchmarking
                )
        }
        IpAddr::V6(ip) => {
            // Only 2000::/3; excludes mapped/compatible IPv4, NAT64 prefixes,
            // unspecified, loopback, link/site/unique-local, and multicast.
            let [a, b, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x01ff) // protocol assignments including Teredo
                        | (0x2001, 0x0db8) // documentation
                        | (0x2002, _) // 6to4
                        | (0x3fff, 0..=0x0fff) // documentation
                )
        }
    }
}

#[cfg(test)]
mod tests;
