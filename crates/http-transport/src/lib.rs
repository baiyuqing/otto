//! Otto's HTTP infrastructure: the process-wide rustls crypto provider and
//! the reqwest client constructors that depend on it ([`tls_provider`]), and
//! Server-Sent Events ([`sse`]): the parser for streamed responses and the
//! framing of the `otto serve` event stream. It has no workspace
//! dependencies and is unrelated to the event schema in `otto-events`.

pub mod destination;
pub mod sse;
pub mod tls_provider;
