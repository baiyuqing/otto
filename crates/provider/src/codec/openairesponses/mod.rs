//! The ChatGPT backend Responses API wire codec.
//!
//! The wire half of the ChatGPT Responses provider: request translation
//! ([`protocol`]) and the server-sent-event response assembler ([`stream`]).
//! The HTTP half — the client, its timeouts, its redirect policy, and its
//! credential redaction — is not here. It lives in `chatgpt` of `otto-provider`,
//! which drives these two modules.
//!
//! The HTTP client classifies bounded non-success bodies separately from
//! streaming errors; recognized HTTP details do not trigger overflow recovery.
//!
//! Ownership: nothing in this module holds shared or global state. Free
//! functions borrow their input and return owned values;
//! [`stream::StreamAssembler`] owns the partial state of exactly one response
//! and is moved, not shared.
//!
//! Concurrency: there is no interior mutability and no static mutable state, so
//! separate calls and separate assemblers never interact. Two responses decode
//! concurrently by using two assemblers.
//!
//! Errors: [`stream::StreamError`] covers every rejected response body.

pub mod protocol;
pub mod stream;
