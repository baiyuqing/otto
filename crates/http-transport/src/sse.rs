//! Server-Sent Events (SSE).
//!
//! - [`parser`]: the WHATWG parser for SSE streams that other servers send,
//!   used for provider and MCP responses.
//! - [`frame`]: the framing of the `otto serve` event stream, written by
//!   `otto-http-server` and read by the HTTP client and the browser.

pub mod frame;
pub mod parser;
