//! The policies that decide when a turn must stop.
//!
//! - [`budget`]: the token, provider-step and active-time budget of a root
//!   turn and the turns it starts.
//! - [`progress`]: the guard that stops a turn that repeats the same tool
//!   calls or keeps receiving tool errors.
//!
//! The outcomes these policies produce (`Exceeded`, `Stall`) and the pause
//! handle through which a tool marks a holder as waiting for a user decision
//! are contracts of `otto-core`, in `otto_core::budget` and
//! `otto_core::progress`.

pub mod budget;
pub mod progress;
