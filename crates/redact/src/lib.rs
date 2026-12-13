//! Detects and removes secrets and personal data from text at process and
//! provider boundaries.
//!
//! - [`redactor`]: the `Redactor` that rewrites provider requests, tool output
//!   and errors.
//! - [`safetext`]: deterministic text canonicalization shared by the redactor
//!   and the URL checks.
//! - [`tool_arguments`]: the reserved-placeholder contract for tool arguments.
//! - [`urlprivacy`]: private URL userinfo extraction.

pub mod redactor;
pub mod safetext;
pub mod tool_arguments;
pub mod urlprivacy;

mod gourl;
