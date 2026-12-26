//! Address checks shared by outbound clients. Callers authorize names and
//! ports before resolution; a resolver profile never grants network access.
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

mod tunnel;

/// Return the explicitly trusted loopback SOCKS port for an already authorized
/// filtered request. This delegates final address checks, unlike `resolve_tunnel`.
/// Call before and after connecting; never expose this port to the child.
pub async fn filtered_relay(host: &str, answers: &[SocketAddr]) -> Option<u16> {
    let host = host.to_owned();
    let answers = answers.to_vec();
    tokio::task::spawn_blocking(move || tunnel::relay(&host, &answers))
        .await
        .ok()?
}

fn benchmarking_v4(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [198, 18..=19, ..])
}

/// Candidate for independent verification, never a dialable address.
pub fn synthetic(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if benchmarking_v4(v4))
}

/// Conservative global unicast only, including for every delegated answer.
pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !benchmarking_v4(ip)
                && !matches!(
                    ip.octets(),
                    [0 | 224.., ..]
                        | [100, 64..=127, ..]
                        | [168, 63, 129, 16]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x01ff) | (0x2001, 0x0db8) | (0x2002, _) | (0x3fff, 0..=0x0fff)
                )
        }
    }
}

/// Re-resolve only an entirely synthetic answer set through a matching
/// administrator-enrolled TLS resolver. Never fall back to dialing the input.
pub async fn resolve_tunnel(
    host: &str,
    port: u16,
    answers: &[SocketAddr],
) -> Option<Vec<SocketAddr>> {
    if answers.is_empty()
        || !answers
            .iter()
            .all(|a| a.port() == port && synthetic(a.ip()))
    {
        return None;
    }
    tunnel::resolve(host, port, answers).await
}
