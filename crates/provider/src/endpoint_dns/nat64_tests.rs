//! NAT64 (`64:ff9b::/96`) answers are judged by the IPv4 address they embed:
//! a metadata address is forbidden, a private address is not.

use super::*;

#[test]
fn nat64_embedding_of_a_metadata_address_is_forbidden() {
    // 64:ff9b::6464:64c8 embeds 100.100.100.200 and 64:ff9b::a83f:8110
    // embeds 168.63.129.16. Both bytes of each segment form the IPv4 octets.
    for address in ["64:ff9b::6464:64c8", "64:ff9b::a83f:8110"] {
        assert!(forbidden(address.parse().unwrap()), "{address}");
    }
}

#[test]
fn nat64_embedding_of_a_private_address_is_allowed() {
    // 64:ff9b::a00:1 embeds 10.0.0.1 and 64:ff9b::c0a8:101 embeds
    // 192.168.1.1: private addresses are not metadata or link-local.
    for address in ["64:ff9b::a00:1", "64:ff9b::c0a8:101"] {
        assert!(!forbidden(address.parse().unwrap()), "{address}");
    }
}
