//! Native provider adapters.
//!
//! The neutral contract ([`otto_core::provider::Provider`]) lives in
//! `otto-core`. This crate owns what talks to a model provider: the wire
//! codecs (`codec`), the HTTP transport (connection settings, the retry
//! policy, credential redaction) and the model catalog. The ChatGPT sign-in
//! flow and its credential storage are in `otto-auth`.

pub mod catalog;
mod catalog_cache;
pub mod chatgpt;
pub mod claude;
pub mod codec;
mod endpoint_dns;
mod http_error;
pub mod openaicompat;
/// Helpers shared by the provider tests that run against a loopback origin.
#[cfg(test)]
mod origin_tests;
mod retry;
mod service;
