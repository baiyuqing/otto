//! Real Seatbelt and real loopback sockets. No request needs public DNS.
use super::*;
use crate::network::NetworkPolicy;
use crate::{Driver, Request, Streams};

async fn apply(fixture: &Reconfigure, policy: NetworkPolicy) -> Result<(), Error> {
    fixture
        .driver
        .reconfigure_with_policy(
            vec![],
            vec![],
            vec![fixture.workspace.to_str().unwrap().into()],
            NetworkMode::Filtered,
            policy,
            &CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn proxy_is_the_only_default_outlet_and_local_ports_are_explicit() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let direct = format!("/usr/bin/nc -G 1 -z 127.0.0.1 {port}");
    apply(&fixture, NetworkPolicy::default()).await.unwrap();
    assert!(fixture.driver.capabilities().network_filtered);
    assert!(!run_script(&fixture, &direct).await.0);
    let (ok, output) = run_script_with_env(&fixture,
        r#"test -z "$NO_PROXY" && test "$https_proxy" = "$HTTPS_PROXY" && printf '%s' "$HTTPS_PROXY""#,
        vec!["NO_PROXY=*".into(),"https_proxy=invalid".into()]).await;
    assert!(ok && output.starts_with("http://otto:[redacted]@127.0.0.1:"));
    let status = run_status(
        &fixture,
        "/usr/bin/curl -q -sS --max-time 4 https://blocked.example/",
        true,
    )
    .await;
    assert_ne!(status.code, 0);
    assert!(status.proxy_failure_codes.is_empty());
    assert!(
        status
            .denials
            .iter()
            .any(|d| d.operation == "network-proxy" && d.target == "blocked.example:443"),
        "{:?}",
        status.denials
    );
    let policy = NetworkPolicy {
        allowed_local_ports: vec![port],
        allow_local_binding: true,
        ..Default::default()
    };
    apply(&fixture, policy.clone()).await.unwrap();
    assert!(run_script(&fixture, &direct).await.0);
    let invalid = NetworkPolicy {
        allowed_local_ports: vec![0],
        ..Default::default()
    };
    assert!(apply(&fixture, invalid).await.is_err());
    assert_eq!(fixture.driver.network_policy(), policy);
    apply(&fixture, NetworkPolicy::default()).await.unwrap();
    assert!(!run_script(&fixture, &direct).await.0);
}

#[tokio::test]
async fn explicit_denies_survive_grants_and_policy_only_reload() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let policy = NetworkPolicy {
        unknown_domain: "ask".into(),
        denied_domains: vec!["*.example.org".into()],
        ..Default::default()
    };
    let execute = || async {
        let request = Request {
            argv: vec!["/usr/bin/true".into()],
            dir: fixture.workspace.clone(),
            network_destination: Some("sub.example.org:443".into()),
            ..Default::default()
        };
        let mut out = std::io::sink();
        let mut err = std::io::sink();
        fixture
            .driver
            .execute(
                request,
                Streams {
                    stdout: &mut out,
                    stderr: &mut err,
                },
                &CancellationToken::new(),
            )
            .await
    };
    apply(&fixture, policy.clone()).await.unwrap();
    assert_eq!(execute().await.1, Err(Error::InvalidRequest));
    apply(
        &fixture,
        NetworkPolicy {
            denied_domains: vec![],
            ..policy
        },
    )
    .await
    .unwrap();
    assert!(execute().await.1.is_ok());
    apply(&fixture, NetworkPolicy::default()).await.unwrap();
    assert_eq!(execute().await.1, Err(Error::InvalidRequest));
}
