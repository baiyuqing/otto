//! Only an administrator can enroll resolver/tunnel pairs. Route matching
//! selects a profile; TLS authenticates the resolver, not the route. Synthetic
//! addresses are never dialled, even after successful delegation.
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

use super::{benchmarking_v4, public_ip};

mod doh;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    interface: String,
    source: Ipv4Addr,
    resolver: String,
    address: Ipv4Addr,
}

fn dns_name(name: &str) -> bool {
    name.len() <= 253
        && name.contains('.')
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && matches!(url::Host::parse(name), Ok(url::Host::Domain(_)))
}

fn select(bytes: &[u8], source: Ipv4Addr) -> Option<Profile> {
    let profiles: Vec<Profile> = serde_json::from_slice(bytes).ok()?;
    if profiles.len() > 32
        || profiles.iter().any(|p| {
            !benchmarking_v4(p.source)
                || !public_ip(p.address.into())
                || !dns_name(&p.resolver)
                || p.resolver != p.resolver.to_ascii_lowercase()
                || p.interface.is_empty()
                || p.interface.len() > 15
                || !p
                    .interface
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    {
        return None;
    }
    let mut matches = profiles.into_iter().filter(|p| p.source == source);
    let profile = matches.next()?;
    matches.next().is_none().then_some(profile)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn managed(file_name: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    #[cfg(target_os = "macos")]
    let path = std::path::Path::new("/private/etc/otto").join(file_name);
    #[cfg(target_os = "linux")]
    let path = std::path::Path::new("/etc/otto").join(file_name);
    // Refuse writable parents and symlinks as well as writable files. Open
    // only a bounded, regular file and check the actual descriptor again.
    let trusted = |m: &std::fs::Metadata| m.uid() == 0 && m.mode() & 0o022 == 0;
    for parent in path.ancestors().skip(1) {
        let meta = parent.symlink_metadata().ok()?;
        if !meta.is_dir() || !trusted(&meta) {
            return None;
        }
    }
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || !trusted(&meta) {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    if !trusted(&opened) || opened.dev() != meta.dev() || opened.ino() != meta.ino() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(16385).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= 16384).then_some(bytes)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn managed(_: &str) -> Option<Vec<u8>> {
    None
}

fn active(answers: &[SocketAddr]) -> Option<Profile> {
    select(&managed("web-resolvers.json")?, route_source(answers)?)
}

fn route_source(answers: &[SocketAddr]) -> Option<Ipv4Addr> {
    let mut source = None;
    for answer in answers {
        let IpAddr::V4(ip) = answer.ip() else {
            return None;
        };
        if !benchmarking_v4(ip) {
            return None;
        }
        // UDP connect selects a source without sending application data.
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect((ip, 443)).ok()?;
        let IpAddr::V4(local) = socket.local_addr().ok()?.ip() else {
            return None;
        };
        if ip == local || source.replace(local).is_some_and(|prev| prev != local) {
            return None;
        }
    }
    source
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Relay {
    source: Ipv4Addr,
    socks_port: u16,
    hosts: Vec<String>,
}

fn select_relay(bytes: &[u8], source: Ipv4Addr, host: &str) -> Option<u16> {
    let relay: Relay = serde_json::from_slice(bytes).ok()?;
    (relay.source == source
        && benchmarking_v4(source)
        && relay.socks_port != 0
        && relay.hosts.len() <= 32
        && relay
            .hosts
            .iter()
            .all(|h| dns_name(h) && *h == h.to_ascii_lowercase())
        && relay.hosts.iter().any(|h| h == host))
    .then_some(relay.socks_port)
}

pub(super) fn relay(host: &str, answers: &[SocketAddr]) -> Option<u16> {
    if answers.len() > 32 || answers.iter().any(|a| a.port() != 443) {
        return None;
    }
    select_relay(
        &managed("filtered-relay.json")?,
        route_source(answers)?,
        host,
    )
}

fn verified(
    port: u16,
    before: &Profile,
    after: Profile,
    ips: Vec<IpAddr>,
) -> Option<Vec<SocketAddr>> {
    if ips.is_empty() || !ips.iter().copied().all(public_ip) || &after != before {
        return None;
    }
    Some(
        ips.into_iter()
            .map(|ip| SocketAddr::new(ip, port))
            .collect(),
    )
}

pub(super) async fn resolve(
    host: &str,
    port: u16,
    answers: &[SocketAddr],
) -> Option<Vec<SocketAddr>> {
    if answers.len() > 32 || !dns_name(host) {
        return None;
    }
    let snapshot = || {
        let answers = answers.to_vec();
        async move {
            tokio::task::spawn_blocking(move || active(&answers))
                .await
                .ok()
                .flatten()
        }
    };
    resolve_with(port, snapshot, |profile| async move {
        doh::lookup(&profile, host).await
    })
    .await
}

async fn resolve_with<S, T, Q, U>(port: u16, current: S, query: Q) -> Option<Vec<SocketAddr>>
where
    S: Fn() -> T,
    T: std::future::Future<Output = Option<Profile>>,
    Q: FnOnce(Profile) -> U,
    U: std::future::Future<Output = Result<Vec<IpAddr>, ()>>,
{
    let before = current().await?;
    let ips = query(before.clone()).await.ok()?;
    verified(port, &before, current().await?, ips)
}

#[cfg(test)]
mod tests;
