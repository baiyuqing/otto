//! Choosing which history to compact, and building and validating the summary
//! request and its checkpoint block format.
//!
//! The crate holds the functions of a compaction that read no agent state:
//! select the safe prefix, build the summary request, validate the summary
//! text and render the checkpoint blocks. The agent loop in `otto-agent` owns
//! the provider calls, hooks, turn budget and session writes around them.
//!
//! The crate performs no I/O. Request sizing arrives through the
//! `RequestSizer` port inside [`budget::CompactionRequestSettings`].

pub mod budget;
pub mod citations;
pub mod compaction_select;
pub mod memory_references;
pub mod response;
pub mod summary;
pub mod summary_details;
pub mod summary_validate;

#[cfg(test)]
mod summary_provenance_tests;
#[cfg(test)]
mod tests;
