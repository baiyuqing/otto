//! Native provider adapters.
//!
//! The neutral contract ([`otto_core::provider::Provider`]) lives in
//! `otto-core`. This crate owns what talks to a model provider: the wire
//! codecs (`codec`), the HTTP transport (connection settings, the retry
//! policy, credential redaction), the model catalog, and the ChatGPT login
//! and credential storage (`auth`).

pub mod auth;
pub mod catalog;
mod catalog_cache;
pub mod chatgpt;
pub mod claude;
pub mod codec;
mod endpoint_dns;
pub mod openaicompat;
/// Helpers shared by the provider tests that run against a loopback origin.
#[cfg(test)]
mod origin_tests;
mod random;
mod retry;
