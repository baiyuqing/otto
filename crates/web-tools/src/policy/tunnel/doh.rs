//! DNS JSON over an HTTPS connection pinned to the enrolled tunnel and resolver.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::Deserialize;

use super::super::public_ip;
use super::Profile;

const DNS_JSON: &str = "application/dns-json";
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BODY: usize = 64 * 1024;
const MAX_ANSWERS: usize = 128;
const CNAME: u16 = 5;

#[derive(Clone, Copy)]
enum AddressType {
    A,
    Aaaa,
}

impl AddressType {
    fn query(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::Aaaa => "AAAA",
        }
    }

    fn code(self) -> u16 {
        match self {
            Self::A => 1,
            Self::Aaaa => 28,
        }
    }

    fn parse(self, data: &str) -> Result<IpAddr, ()> {
        let addr = data.parse::<IpAddr>().map_err(|_| ())?;
        (matches!(
            (self, addr),
            (Self::A, IpAddr::V4(_)) | (Self::Aaaa, IpAddr::V6(_))
        ) && public_ip(addr))
        .then_some(addr)
        .ok_or(())
    }
}

// The configured override is the only way the resolver itself can be resolved.
struct NoDns;

impl Resolve for NoDns {
    fn resolve(&self, _: Name) -> Resolving {
        Box::pin(async { Err(std::io::Error::other("no bootstrap override").into()) })
    }
}

pub(super) async fn lookup(profile: &Profile, host: &str) -> Result<Vec<IpAddr>, ()> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) || host_name(host).is_none() {
        return Err(());
    }
    let endpoint =
        Url::parse(&format!("https://{}/dns-query", profile.resolver)).map_err(|_| ())?;
    let resolver = endpoint.domain().ok_or(())?;
    let builder = otto_http_transport::tls_provider::http_client_builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(TIMEOUT)
        .local_address(IpAddr::V4(profile.source))
        .dns_resolver(Arc::new(NoDns))
        .resolve(resolver, SocketAddr::from((profile.address, 443)));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let builder = builder.interface(&profile.interface);
    let client = builder.build().map_err(|_| ())?;

    // A failed family must not be hidden by a successful one. NOERROR with no
    // records for one family is fine, provided the other yields addresses.
    let (mut v4, v6) = tokio::try_join!(
        query(&client, &endpoint, host, AddressType::A),
        query(&client, &endpoint, host, AddressType::Aaaa),
    )?;
    v4.extend(v6);
    if v4.is_empty() { Err(()) } else { Ok(v4) }
}

fn request(client: &Client, endpoint: &Url, host: &str, kind: AddressType) -> RequestBuilder {
    client
        .get(endpoint.clone())
        .header(ACCEPT, DNS_JSON)
        .query(&[("name", host), ("type", kind.query())])
}

async fn query(
    client: &Client,
    endpoint: &Url,
    host: &str,
    kind: AddressType,
) -> Result<Vec<IpAddr>, ()> {
    let mut response = request(client, endpoint, host, kind)
        .send()
        .await
        .map_err(|_| ())?;
    check_response(
        response.status(),
        response.headers(),
        response.content_length(),
    )?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if chunk.len() > MAX_BODY - body.len() {
            return Err(());
        }
        body.extend_from_slice(&chunk);
    }
    parse(&body, host, kind)
}

fn check_response(
    status: StatusCode,
    headers: &reqwest::header::HeaderMap,
    content_length: Option<u64>,
) -> Result<(), ()> {
    let mut values = headers.get_all(CONTENT_TYPE).iter();
    let media_type = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    (status == StatusCode::OK
        && media_type.is_some_and(|value| value.trim().eq_ignore_ascii_case(DNS_JSON))
        && values.next().is_none()
        && content_length.is_none_or(|len| len <= MAX_BODY as u64))
    .then_some(())
    .ok_or(())
}

#[derive(Deserialize)]
struct DnsMessage {
    #[serde(rename = "Status")]
    status: u16,
    #[serde(rename = "TC")]
    truncated: bool,
    #[serde(rename = "Question")]
    questions: Vec<RecordName>,
    #[serde(rename = "Answer", default)]
    answers: Vec<Answer>,
}

#[derive(Deserialize)]
struct RecordName {
    name: String,
    #[serde(rename = "type")]
    kind: u16,
}

#[derive(Deserialize)]
struct Answer {
    name: String,
    #[serde(rename = "type")]
    kind: u16,
    #[serde(rename = "TTL", default)]
    _ttl: u32,
    data: String,
}

#[derive(Default)]
struct RecordSet {
    alias: Option<String>,
    addresses: Vec<IpAddr>,
}

fn host_name(name: &str) -> Option<&str> {
    let name = name.strip_suffix('.').unwrap_or(name);
    (name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        }))
    .then_some(name)
}

fn parse(body: &[u8], host: &str, kind: AddressType) -> Result<Vec<IpAddr>, ()> {
    if body.len() > MAX_BODY {
        return Err(());
    }
    let message: DnsMessage = serde_json::from_slice(body).map_err(|_| ())?;
    let [question] = message.questions.as_slice() else {
        return Err(());
    };
    let host = host_name(host).ok_or(())?.to_ascii_lowercase();
    if message.status != 0
        || message.truncated
        || question.kind != kind.code()
        || !host_name(&question.name).is_some_and(|name| name.eq_ignore_ascii_case(&host))
        || message.answers.len() > MAX_ANSWERS
    {
        return Err(());
    }

    let mut records = HashMap::<String, RecordSet>::new();
    for answer in message.answers {
        let name = host_name(&answer.name).ok_or(())?.to_ascii_lowercase();
        let set = records.entry(name).or_default();
        if answer.kind == CNAME && set.alias.is_none() && set.addresses.is_empty() {
            set.alias = Some(host_name(&answer.data).ok_or(())?.to_ascii_lowercase());
        } else if answer.kind == kind.code() && set.alias.is_none() {
            let addr = kind.parse(&answer.data)?;
            if !set.addresses.contains(&addr) {
                set.addresses.push(addr);
            }
        } else {
            return Err(());
        }
    }

    // Follow only a CNAME chain rooted at the question. Every answer must
    // belong to that chain, and only its terminal owner may have addresses.
    let mut owner = host.as_str();
    let mut seen = HashSet::new();
    let mut addresses = Vec::new();
    while let Some(set) = records.get(owner) {
        if !seen.insert(owner) {
            return Err(());
        }
        if let Some(alias) = &set.alias {
            owner = alias;
        } else {
            addresses.extend_from_slice(&set.addresses);
            break;
        }
    }
    if seen.len() != records.len() {
        return Err(());
    }
    Ok(addresses)
}

#[cfg(test)]
#[path = "doh_tests.rs"]
mod tests;
