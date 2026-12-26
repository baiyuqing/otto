use super::*;

#[test]
fn checks_complete_answer_shape() {
    let public: SocketAddr = "1.1.1.1:443".parse().unwrap();
    assert!(valid_addresses(&[public; MAX_ANSWERS], 443));
    assert!(!valid_addresses(&[public; MAX_ANSWERS + 1], 443));
    assert!(!valid_addresses(&[public], 80));
    assert!(!valid_addresses(&[], 443));
}

#[test]
fn filters_special_ranges() {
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
        assert!(!public_ip(ip.parse().unwrap()), "{ip}");
    }
}
