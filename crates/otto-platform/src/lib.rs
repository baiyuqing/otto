//! Process-wide primitives of Otto with no domain knowledge: the pinned POSIX
//! file driver, logging and deadline helpers, TLS provider selection,
//! child-process tracking and process identity.
//! They sit between `otto-core` and `otto-runtime`.

pub mod child_fence;
pub mod deadline;
pub mod fsops;
pub mod herdr;
pub mod hex;
pub mod log;
pub mod process_identity;
pub mod random;
pub mod sse;
pub mod tls_provider;
