use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Failure, Ipv4Addr, NetworkPolicy, Proxy, TcpListener, TcpStream, io, timeout};

mod tunnel;

const WAIT: Duration = Duration::from_secs(3);
const ALLOWED: &str = "allowed.example";
const BLOCKED: &str = "blocked.example";

#[derive(Default, Clone)]
struct Dials(Arc<Mutex<Vec<(String, u16)>>>);

impl Dials {
    fn record(&self, host: String, port: u16) {
        self.0.lock().unwrap().push((host, port));
    }

    fn assert(&self, expected: &[(&str, u16)]) {
        let calls = self.0.lock().unwrap();
        let calls: Vec<_> = calls
            .iter()
            .map(|(host, port)| (host.as_str(), *port))
            .collect();
        assert_eq!(calls, expected);
    }
}

fn policy() -> NetworkPolicy {
    NetworkPolicy {
        allowed_domains: vec![ALLOWED.into(), BLOCKED.into()],
        denied_domains: vec![BLOCKED.into()],
        ..NetworkPolicy::default()
    }
}

async fn failed_upstream_proxy() -> (Proxy, Dials) {
    let dials = Dials::default();
    let recorded = dials.clone();
    let proxy = Proxy::listen(policy(), None, move |host, port| {
        recorded.record(host, port);
        async { Err(Failure::UpstreamConnectFailed) }
    })
    .await
    .unwrap();
    (proxy, dials)
}

async fn client(proxy: &Proxy) -> TcpStream {
    timeout(
        WAIT,
        TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port())),
    )
    .await
    .unwrap()
    .unwrap()
}

async fn send(client: &mut TcpStream, bytes: &[u8]) {
    timeout(WAIT, client.write_all(bytes))
        .await
        .unwrap()
        .unwrap();
}

async fn receive<const N: usize>(client: &mut TcpStream) -> [u8; N] {
    let mut reply = [0; N];
    timeout(WAIT, client.read_exact(&mut reply))
        .await
        .unwrap()
        .unwrap();
    reply
}

async fn expect_eof(client: &mut TcpStream) {
    let mut spare = [0];
    assert_eq!(
        timeout(WAIT, client.read(&mut spare))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

fn basic(scheme: &str, username: &str, token: &str) -> String {
    let encoded = STANDARD.encode(format!("{username}:{token}"));
    format!("Proxy-Authorization: {scheme} {encoded}\r\n")
}

fn http_request(method: &str, target: &str, headers: &str) -> String {
    format!("{method} {target} HTTP/1.1\r\nHost: {target}\r\n{headers}\r\n")
}

async fn http_reply(client: &mut TcpStream) -> String {
    let mut head = Vec::new();
    timeout(WAIT, async {
        while !head.ends_with(b"\r\n\r\n") && head.len() < 1024 {
            head.push(client.read_u8().await?);
        }
        Ok::<_, io::Error>(())
    })
    .await
    .unwrap()
    .unwrap();
    assert!(head.ends_with(b"\r\n\r\n"));
    String::from_utf8(head).unwrap()
}

async fn http_case(proxy: &Proxy, request: &str, status: u16) -> String {
    let mut client = client(proxy).await;
    send(&mut client, request.as_bytes()).await;
    let reply = http_reply(&mut client).await;
    assert!(
        reply.starts_with(&format!("HTTP/1.1 {status} ")),
        "{reply:?}"
    );
    reply
}

async fn socks_method(proxy: &Proxy) -> TcpStream {
    let mut client = client(proxy).await;
    send(&mut client, &[5, 2, 0, 2]).await;
    assert_eq!(receive::<2>(&mut client).await, [5, 2]);
    client
}

fn socks_auth(version: u8, username: &[u8], token: &[u8]) -> Vec<u8> {
    let mut frame = vec![version, username.len().try_into().unwrap()];
    frame.extend_from_slice(username);
    frame.push(token.len().try_into().unwrap());
    frame.extend_from_slice(token);
    frame
}

async fn socks_client(proxy: &Proxy) -> TcpStream {
    let mut client = socks_method(proxy).await;
    send(
        &mut client,
        &socks_auth(1, b"otto", proxy.token().as_bytes()),
    )
    .await;
    assert_eq!(receive::<2>(&mut client).await, [1, 0]);
    client
}

fn socks_connect(host: &[u8], port: u16) -> Vec<u8> {
    let mut frame = vec![5, 1, 0, 3, host.len().try_into().unwrap()];
    frame.extend_from_slice(host);
    frame.extend_from_slice(&port.to_be_bytes());
    frame
}

async fn expect_socks_reply(client: &mut TcpStream, status: u8) {
    assert_eq!(
        receive::<10>(client).await,
        [5, status, 0, 1, 0, 0, 0, 0, 0, 0]
    );
}

#[tokio::test]
async fn http_requires_basic_proxy_credentials() {
    let (proxy, dials) = failed_upstream_proxy().await;
    let origin_auth =
        basic("Basic", "otto", proxy.token()).replace("Proxy-Authorization", "Authorization");
    for headers in [
        String::new(),
        origin_auth,
        basic("Basic", "other", proxy.token()),
        basic("Basic", "otto", "wrong"),
        basic("Bearer", "otto", proxy.token()),
        "Proxy-Authorization: Basic !!!\r\n".into(),
    ] {
        let reply = http_case(
            &proxy,
            &http_request("CONNECT", "allowed.example:443", &headers),
            407,
        )
        .await;
        assert!(reply.contains("\r\nProxy-Authenticate: Basic "));
    }
    dials.assert(&[]);
    assert!(proxy.denials().is_empty());
}

#[tokio::test]
async fn http_rejects_non_connect_ambiguous_and_oversized_requests_before_upstream() {
    let (proxy, dials) = failed_upstream_proxy().await;
    let auth = basic("Basic", "otto", proxy.token());
    for target in [
        "allowed.example",
        "allowed.example:0",
        "allowed.example:+80",
        "allowed.example:080",
        "allowed.example:65536",
        "allowed.example:80/path",
        "allowed.example.:80",
        "localhost:80",
        "127.0.0.1:80",
        "0177.0.1:80",
        "[::1]:80",
        "https://allowed.example:443",
        "user@allowed.example:443",
    ] {
        http_case(&proxy, &http_request("CONNECT", target, &auth), 400).await;
    }
    let target = "allowed.example:443";
    http_case(&proxy, &http_request("GET", target, &auth), 405).await;
    for extra in [
        "Host: allowed.example:443\r\n",
        "X : y\r\n",
        " continuation\r\n",
        "X: a\0b\r\n",
        "Content-Length: 1\r\n",
        "Content-Length: 0\r\nContent-Length: 0\r\n",
        "Transfer-Encoding: chunked\r\n",
        "proxy-authorization: Basic duplicate\r\n",
    ] {
        http_case(
            &proxy,
            &http_request("CONNECT", target, &format!("{auth}{extra}")),
            400,
        )
        .await;
    }
    for request in [
        format!("CONNECT {target} HTTP/1.1\r\n{auth}\r\n"),
        format!("CONNECT {target} HTTP/1.1\r\nHost: allowed.example:444\r\n{auth}\r\n"),
        format!("CONNECT {target} HTTP/1.1\r\nHost: blocked.example\r\n{auth}\r\n"),
        format!("CONNECT  {target} HTTP/1.1\r\nHost: {target}\r\n{auth}\r\n"),
        format!("CONNECT {target} HTTP/2.0\r\nHost: {target}\r\n{auth}\r\n"),
    ] {
        http_case(&proxy, &request, 400).await;
    }
    http_case(&proxy, &format!("CONNECT {target} HTTP/1.1\n"), 400).await;
    // Exactly 8192 bytes without a terminator must fail without waiting for EOF.
    let mut oversized = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{auth}X-Fill: ");
    oversized.push_str(&"a".repeat(8192 - oversized.len()));
    http_case(&proxy, &oversized, 431).await;
    dials.assert(&[]);
    assert!(proxy.denials().is_empty());
}

#[tokio::test]
async fn socks_negotiation_and_authentication_do_not_fall_back() {
    let (proxy, dials) = failed_upstream_proxy().await;
    for greeting in [&[5, 1, 0][..], &[5, 0][..]] {
        let mut client = client(&proxy).await;
        send(&mut client, greeting).await;
        assert_eq!(receive::<2>(&mut client).await, [5, 255]);
        expect_eof(&mut client).await;
    }
    for frame in [
        socks_auth(1, b"other", proxy.token().as_bytes()),
        socks_auth(1, b"otto", b"wrong"),
        socks_auth(1, b"", proxy.token().as_bytes()),
        socks_auth(1, b"otto", b""),
        vec![2],
    ] {
        let mut client = socks_method(&proxy).await;
        send(&mut client, &frame).await;
        assert_eq!(receive::<2>(&mut client).await, [1, 1]);
        expect_eof(&mut client).await;
    }
    dials.assert(&[]);
    assert!(proxy.denials().is_empty());
}

#[tokio::test]
async fn socks_rejects_non_connect_non_domain_and_malformed_requests_before_upstream() {
    let (proxy, dials) = failed_upstream_proxy().await;
    for (frame, status) in [
        (vec![5, 2, 0, 3], 7), // BIND
        (vec![5, 3, 0, 3], 7), // UDP ASSOCIATE
        (vec![5, 1, 0, 1], 8), // IPv4
        (vec![5, 1, 0, 4], 8), // IPv6
        (vec![5, 1, 0, 9], 8),
        (vec![5, 1, 1, 3], 1),
        (vec![4, 1, 0, 3], 1),
        (socks_connect(b"", 443), 1),
        (socks_connect(b"allowed.example", 0), 1),
        (socks_connect(b"localhost", 443), 1),
        (socks_connect(b"127.0.0.1", 443), 1),
        (socks_connect(b"0x7f.0x1", 443), 1),
        (socks_connect(b"allowed.example.", 443), 1),
        (socks_connect(b"allowed.example\0", 443), 1),
        (socks_connect(b"\xff.example", 443), 1),
    ] {
        let mut client = socks_client(&proxy).await;
        send(&mut client, &frame).await;
        expect_socks_reply(&mut client, status).await;
        expect_eof(&mut client).await;
    }
    dials.assert(&[]);
    assert!(proxy.denials().is_empty());
}

#[tokio::test]
async fn policy_denial_precedes_upstream_and_is_recorded_once_across_protocols() {
    let (proxy, dials) = failed_upstream_proxy().await;
    let auth = basic("Basic", "otto", proxy.token());
    http_case(
        &proxy,
        &http_request("CONNECT", "BlOcKeD.Example:443", &auth),
        403,
    )
    .await;
    let mut client = socks_client(&proxy).await;
    send(&mut client, &socks_connect(BLOCKED.as_bytes(), 443)).await;
    expect_socks_reply(&mut client, 2).await;
    expect_eof(&mut client).await;
    dials.assert(&[]);
    let denials = proxy.denials();
    assert_eq!(denials.len(), 1);
    assert_eq!(denials[0].operation, "network-proxy");
    assert_eq!(denials[0].target, "blocked.example:443");
    assert!(proxy.failure_codes().is_empty());
}

#[tokio::test]
async fn permitted_destinations_that_fail_dial_get_protocol_specific_failures() {
    let (proxy, dials) = failed_upstream_proxy().await;
    // HTTP/1.0 clients need not supply Host, and the scheme is case-insensitive.
    let auth = basic("bAsIc", "otto", proxy.token());
    http_case(
        &proxy,
        &format!("CONNECT Allowed.Example:443 HTTP/1.0\r\n{auth}\r\n"),
        502,
    )
    .await;
    let mut client = socks_client(&proxy).await;
    send(&mut client, &socks_connect(b"ALLOWED.EXAMPLE", 8443)).await;
    expect_socks_reply(&mut client, 1).await;
    dials.assert(&[(ALLOWED, 443), (ALLOWED, 8443)]);
    assert!(proxy.denials().is_empty());
    assert_eq!(proxy.failure_codes(), ["upstream_connect_failed"]);
}

#[tokio::test]
async fn credentials_and_granted_tunnels_end_with_the_invocation() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let policy = NetworkPolicy {
        unknown_domain: "ask".into(),
        ..Default::default()
    };
    let proxy = Proxy::listen(
        policy.clone(),
        Some("one.example:443".into()),
        move |_, _| async move {
            TcpStream::connect(address)
                .await
                .map_err(|_| Failure::UpstreamConnectFailed)
        },
    )
    .await
    .unwrap();
    let next = Proxy::start(policy, None).await.unwrap();
    let auth = basic("Basic", "otto", proxy.token());
    let request = http_request("CONNECT", "one.example:443", &auth);
    http_case(&next, &request, 407).await;
    let mut connection = client(&proxy).await;
    send(&mut connection, request.as_bytes()).await;
    assert!(
        http_reply(&mut connection)
            .await
            .starts_with("HTTP/1.1 200 ")
    );
    let (mut upstream, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    drop(proxy);
    expect_eof(&mut upstream).await;
    expect_eof(&mut connection).await;
    let mut other = socks_client(&next).await;
    send(&mut other, &socks_connect(b"one.example", 443)).await;
    expect_socks_reply(&mut other, 2).await;
}

#[tokio::test]
async fn allowed_tunnels_preserve_pipelined_payload_and_forward_no_handshake() {
    let upstream = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = upstream.local_addr().unwrap();
    let dials = Dials::default();
    let recorded = dials.clone();
    let proxy = Proxy::listen(policy(), None, move |host, port| {
        recorded.record(host, port);
        async move {
            TcpStream::connect(address)
                .await
                .map_err(|_| Failure::UpstreamConnectFailed)
        }
    })
    .await
    .unwrap();

    for socks in [false, true] {
        let mut client = if socks {
            socks_client(&proxy).await
        } else {
            client(&proxy).await
        };
        let mut frame = if socks {
            socks_connect(b"AlLoWeD.Example", 443)
        } else {
            let auth = basic("Basic", "otto", proxy.token());
            http_request("CONNECT", "AlLoWeD.Example:443", &auth).into_bytes()
        };
        frame.extend_from_slice(b"hello");
        send(&mut client, &frame).await;
        if socks {
            expect_socks_reply(&mut client, 0).await;
        } else {
            let reply = http_reply(&mut client).await;
            assert!(reply.starts_with("HTTP/1.1 200 "));
            assert!(!reply.contains("Content-Length"));
        }
        let (mut server, _) = timeout(WAIT, upstream.accept()).await.unwrap().unwrap();
        assert_eq!(receive::<5>(&mut server).await, *b"hello");
        send(&mut server, b"world").await;
        assert_eq!(receive::<5>(&mut client).await, *b"world");
        client.shutdown().await.unwrap();
        expect_eof(&mut server).await;
    }
    dials.assert(&[(ALLOWED, 443), (ALLOWED, 443)]);
    assert!(proxy.denials().is_empty());
}
