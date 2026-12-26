use super::*;

#[test]
fn relay_requires_exact_host_and_source() {
    let bytes = br#"{"source":"198.18.0.1","socks_port":1080,"hosts":["a.example"]}"#;
    let source = Ipv4Addr::new(198, 18, 0, 1);
    assert_eq!(select_relay(bytes, source, "a.example"), Some(1080));
    assert_eq!(select_relay(bytes, source, "b.a.example"), None);
    assert_eq!(select_relay(bytes, Ipv4Addr::LOCALHOST, "a.example"), None);
    for bad in ["*.example", "127.0.0.1", "a.example."] {
        let config = String::from_utf8_lossy(bytes).replace("a.example", bad);
        assert_eq!(select_relay(config.as_bytes(), source, bad), None);
    }
}

const SETTINGS: &[u8] = br#"[
 {"source":"198.18.0.1","interface":"utun5","resolver":"dns.example","address":"1.1.1.1"},
 {"source":"198.19.0.1","interface":"tun0","resolver":"other.example","address":"8.8.8.8"}
]"#;

fn selected(n: u8) -> Option<Profile> {
    select(SETTINGS, Ipv4Addr::new(198, n, 0, 1))
}

#[test]
fn refuses_ambiguous_and_invalid_enrollments() {
    let source = Ipv4Addr::new(198, 18, 0, 1);
    let settings = std::str::from_utf8(SETTINGS).unwrap();
    for invalid in [
        settings.replace("198.19", "198.18"),
        settings.replace("1.1.1.1", "127.0.0.1"),
        settings.replace("dns.example", "user@dns.example"),
        settings.replace("utun5", ""),
        settings.replace("source", "unknown"),
    ] {
        assert!(select(invalid.as_bytes(), source).is_none());
    }
    assert!(selected(20).is_none());
}

#[tokio::test]
async fn switches_only_to_verified_public_answers_and_preserves_port() {
    for n in [18, 19, 18] {
        let result = resolve_with(
            443,
            || async { selected(n) },
            |p| async move {
                assert_eq!(p.interface, if n == 18 { "utun5" } else { "tun0" });
                Ok(vec!["93.184.216.34".parse().unwrap()])
            },
        )
        .await
        .unwrap();
        assert_eq!(result, ["93.184.216.34:443".parse::<SocketAddr>().unwrap()]);
    }
}

#[tokio::test]
async fn mismatch_revocation_and_unsafe_answers_fail_closed() {
    use std::cell::Cell;
    for next in [19, 20] {
        let active = Cell::new(18);
        let result = resolve_with(
            80,
            || async { selected(active.get()) },
            |_| async {
                active.set(next);
                Ok(vec!["1.1.1.1".parse().unwrap()])
            },
        )
        .await;
        assert!(result.is_none());
    }
    for result in [
        Err(()),
        Ok(vec![]),
        Ok(vec!["1.1.1.1".parse().unwrap(), "::1".parse().unwrap()]),
        Ok(vec!["198.18.0.42".parse().unwrap()]),
    ] {
        assert!(
            resolve_with(80, || async { selected(18) }, |_| async move { result })
                .await
                .is_none()
        );
    }
    assert!(
        resolve_with(
            80,
            || async { None },
            |_| async { panic!("no query without enrollment") }
        )
        .await
        .is_none()
    );
}
