//! Otto's outbound HTTP infrastructure: the process-wide rustls crypto
//! provider and the reqwest client constructors that depend on it
//! ([`tls_provider`]), and the Server-Sent Events parser for streamed
//! responses ([`sse`]). It is unrelated to the `otto serve` protocol and to
//! the `otto-http-server` and `otto-http-client` crates.

pub mod sse;
pub mod tls_provider;
