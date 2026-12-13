//! Process-level primitives with no Otto domain knowledge: the registry of
//! child processes that is killed together on lease loss or panic
//! ([`child_fence`]) and the pid-with-start-time identity of a process
//! ([`process_identity`]).

pub mod child_fence;
pub mod process_identity;
