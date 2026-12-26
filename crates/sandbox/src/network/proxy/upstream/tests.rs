use super::*;

#[test]
fn rejects_mixed_answers_special_ranges_and_wrong_ports() {
    let public: SocketAddr = "1.1.1.1:443".parse().unwrap();
    assert_eq!(validate([public], 443), Some(vec![public]));
    assert!(validate([public], 80).is_none());
    assert!(validate([], 443).is_none());
    for ip in [
        "0.0.0.0",
        "127.0.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "10.0.0.1",
        "172.20.0.1",
        "192.168.0.5",
        "224.0.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fd00::1234",
        "2001:db8::1",
        "2002::1",
        "64:ff9b::1",
    ] {
        let restricted = SocketAddr::new(ip.parse().unwrap(), 443);
        assert!(validate([public, restricted], 443).is_none(), "{ip}");
    }
}
