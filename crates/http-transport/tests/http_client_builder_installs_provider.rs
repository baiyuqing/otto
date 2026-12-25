//! `tls_provider::http_client_builder` installs ring as the process default
//! rustls crypto provider before it returns the builder. The process default
//! is set once per process, and the tests of one test binary share a process,
//! so this file holds one test: no other test can install a provider first.
//! `tests/http_client_installs_provider.rs` checks `http_client` the same way.

use otto_http_transport::tls_provider::http_client_builder;
use tokio_rustls::rustls::crypto::{CryptoProvider, ring};

/// The cipher suites and key exchange groups of `provider`, in preference order.
fn algorithms(provider: &CryptoProvider) -> (Vec<String>, Vec<String>) {
    let suites = provider
        .cipher_suites
        .iter()
        .map(|suite| format!("{:?}", suite.suite()))
        .collect();
    let groups = provider
        .kx_groups
        .iter()
        .map(|group| format!("{:?}", group.name()))
        .collect();
    (suites, groups)
}

#[test]
fn http_client_builder_installs_ring_as_the_process_default() {
    assert!(
        CryptoProvider::get_default().is_none(),
        "no crypto provider is installed before the first call in this process"
    );

    let builder = http_client_builder();

    let installed = CryptoProvider::get_default()
        .expect("http_client_builder installs a process default provider");
    #[expect(
        deprecated,
        reason = "verify the workspace's explicit ring provider choice"
    )]
    let expected = ring::default_provider();
    assert_eq!(algorithms(installed), algorithms(&expected));
    // reqwest's `build` panics when no process default provider is installed.
    builder
        .build()
        .expect("build a client with the installed provider");
}
