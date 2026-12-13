//! I/O-free wire codecs of the providers: request encoding and stream
//! decoding for Claude Messages, OpenAI-compatible chat completions and OpenAI
//! Responses. HTTP, authentication and retries are in the clients of this crate.

pub mod claude;
pub mod openaicompat;
pub mod openairesponses;

#[cfg(test)]
mod dialect_tests;
