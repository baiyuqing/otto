use std::future::pending;
use std::net::SocketAddr;

use super::super::{CONNECT_TIMEOUT, upstream};
use super::{
    ALLOWED, Arc, BLOCKED, Failure, Ipv4Addr, Mutex, Proxy, TcpListener, TcpStream, WAIT, basic,
    client, http_case, http_reply, http_request, policy, receive, send, timeout,
};

const FAKE: &str = "198.18.1.2:443";
const VERIFIED: &str = "1.1.1.1:443";

#[derive(Debug, Eq, PartialEq)]
enum Call {
    Lookup(String, u16),
    Verify(String, u16, Vec<SocketAddr>),
    Dial(Vec<SocketAddr>),
}

#[derive(Clone, Default)]
struct Calls(Arc<Mutex<Vec<Call>>>);

impl Calls {
    fn record(&self, call: Call) {
        self.0.lock().unwrap().push(call);
    }

    fn take(&self) -> Vec<Call> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

async fn mocked_proxy(
    answers: Result<Vec<SocketAddr>, Failure>,
    verified: Option<Vec<SocketAddr>>,
    local: Option<SocketAddr>,
) -> (Proxy, Calls) {
    let calls = Calls::default();
    let log = calls.clone();
    let proxy = Proxy::listen(policy(), None, move |host, port| {
        let answers = answers.clone();
        let verified = verified.clone();
        let (lookup, verify, dial) = (log.clone(), log.clone(), log.clone());
        upstream::connect_with(
            host,
            port,
            move |name, port| async move {
                lookup.record(Call::Lookup(name, port));
                answers
            },
            move |host, port, addresses| async move {
                verify.record(Call::Verify(host, port, addresses));
                verified
                    .map(upstream::Route::Public)
                    .ok_or(Failure::UnverifiedTunnel)
            },
            move |addresses| async move {
                dial.record(Call::Dial(addresses));
                // Never open a real socket to a supplied candidate. Only the
                // success scenario connects to its local fixture.
                let address = local.expect("unexpected dial in rejection case");
                TcpStream::connect(address)
                    .await
                    .map_err(|_| Failure::UpstreamConnectFailed)
            },
        )
    })
    .await
    .unwrap();
    (proxy, calls)
}

fn lookup_call() -> Call {
    Call::Lookup(format!("{ALLOWED}."), 443)
}

fn verify_call() -> Call {
    Call::Verify(ALLOWED.into(), 443, vec![FAKE.parse().unwrap()])
}

fn connect_request(proxy: &Proxy, host: &str) -> String {
    let auth = basic("Basic", "otto", proxy.token());
    http_request("CONNECT", &format!("{host}:443"), &auth)
}

#[tokio::test]
async fn connect_replaces_synthetic_dns_and_tunnels_only_to_verified_address() {
    let fixture = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let verified = VERIFIED.parse().unwrap();
    let (proxy, calls) = mocked_proxy(
        Ok(vec![FAKE.parse().unwrap()]),
        Some(vec![verified]),
        Some(fixture.local_addr().unwrap()),
    )
    .await;

    let mut downstream = client(&proxy).await;
    let mut request = connect_request(&proxy, "Allowed.Example").into_bytes();
    request.extend_from_slice(b"hello");
    send(&mut downstream, &request).await;
    assert!(
        http_reply(&mut downstream)
            .await
            .starts_with("HTTP/1.1 200 ")
    );
    let (mut upstream, _) = timeout(WAIT, fixture.accept()).await.unwrap().unwrap();
    assert_eq!(receive::<5>(&mut upstream).await, *b"hello");
    send(&mut upstream, b"world").await;
    assert_eq!(receive::<5>(&mut downstream).await, *b"world");
    assert_eq!(
        calls.take(),
        [lookup_call(), verify_call(), Call::Dial(vec![verified])]
    );
    assert!(proxy.denials().is_empty());
    assert!(proxy.failure_codes().is_empty());
}

#[tokio::test]
async fn public_dns_connect_bypasses_tunnel_verification() {
    let fixture = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let public = VERIFIED.parse().unwrap();
    let (proxy, calls) =
        mocked_proxy(Ok(vec![public]), None, Some(fixture.local_addr().unwrap())).await;
    let mut downstream = client(&proxy).await;
    send(&mut downstream, connect_request(&proxy, ALLOWED).as_bytes()).await;
    assert!(
        http_reply(&mut downstream)
            .await
            .starts_with("HTTP/1.1 200 ")
    );
    assert_eq!(calls.take(), [lookup_call(), Call::Dial(vec![public])]);
    assert!(proxy.failure_codes().is_empty());
}

#[tokio::test]
async fn denied_connect_never_resolves_and_allowed_unenrolled_connect_never_dials() {
    let (proxy, calls) = mocked_proxy(Ok(vec![FAKE.parse().unwrap()]), None, None).await;
    http_case(&proxy, &connect_request(&proxy, BLOCKED), 403).await;
    assert!(calls.take().is_empty());
    assert!(proxy.failure_codes().is_empty());

    for _ in 0..2 {
        http_case(&proxy, &connect_request(&proxy, ALLOWED), 502).await;
        assert_eq!(calls.take(), [lookup_call(), verify_call()]);
    }
    assert_eq!(proxy.failure_codes(), ["unverified_tunnel"]);
    assert_eq!(proxy.denials().len(), 1);
}

#[tokio::test]
async fn invalid_dns_and_verifier_answers_never_dial() {
    let public = VERIFIED.parse().unwrap();
    let fake = FAKE.parse().unwrap();
    let private = "127.0.0.1:443".parse().unwrap();
    let wrong_port = "1.1.1.1:80".parse().unwrap();
    let scoped = "[2606:4700:4700::1111%1]:443".parse().unwrap();
    let cases = [
        (
            Err(Failure::DnsResolutionFailed),
            None,
            "dns_resolution_failed",
        ),
        (Ok(vec![]), None, "dns_resolution_failed"),
        (Ok(vec![fake, public]), None, "non_public_address"),
        (Ok(vec![fake, private]), None, "non_public_address"),
        (
            Ok(vec!["198.18.1.2:80".parse().unwrap()]),
            None,
            "non_public_address",
        ),
        (Ok(vec![fake; 65]), None, "non_public_address"),
        (Ok(vec![scoped]), None, "non_public_address"),
        (Ok(vec![fake]), Some(vec![]), "non_public_address"),
        (
            Ok(vec![fake]),
            Some(vec![public, fake]),
            "non_public_address",
        ),
        (
            Ok(vec![fake]),
            Some(vec![public, private]),
            "non_public_address",
        ),
        (Ok(vec![fake]), Some(vec![wrong_port]), "non_public_address"),
        (Ok(vec![fake]), Some(vec![scoped]), "non_public_address"),
        (Ok(vec![fake]), Some(vec![public; 65]), "non_public_address"),
    ];
    for (answers, verified, code) in cases {
        let mut expected = vec![lookup_call()];
        if verified.is_some() {
            expected.push(verify_call());
        }
        let (proxy, calls) = mocked_proxy(answers, verified, None).await;
        http_case(&proxy, &connect_request(&proxy, ALLOWED), 502).await;
        assert_eq!(calls.take(), expected);
        assert_eq!(proxy.failure_codes(), [code]);
        assert!(proxy.denials().is_empty());
    }
}

#[tokio::test]
async fn connect_timeout_keeps_wire_failure_and_records_timeout() {
    let (started, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let proxy = Proxy::listen(policy(), None, move |_, _| {
        started.send(()).unwrap();
        pending::<Result<TcpStream, Failure>>()
    })
    .await
    .unwrap();
    let mut client = client(&proxy).await;
    send(&mut client, connect_request(&proxy, ALLOWED).as_bytes()).await;
    timeout(WAIT, observed.recv()).await.unwrap().unwrap();
    tokio::time::pause();
    tokio::time::advance(CONNECT_TIMEOUT + super::Duration::from_millis(1)).await;
    tokio::time::resume();
    assert!(http_reply(&mut client).await.starts_with("HTTP/1.1 502 "));
    assert_eq!(proxy.failure_codes(), ["upstream_timeout"]);
    assert!(proxy.denials().is_empty());
}
