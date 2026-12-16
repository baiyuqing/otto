//! Durable workflows defined in an Argo Workflows style YAML subset.
//!
//! This crate owns the definition format ([`spec`]), its validation
//! ([`validate`]), the `depends`/`when` expression language ([`expr`]), the
//! `{{...}}` substitution ([`template`]), the pure run engine ([`engine`]),
//! the store port and its SQLite adapter ([`store`], [`sqlite`]) and the
//! driver that executes runs through an [`driver::Executor`] port
//! ([`driver`]). The executor that runs agents and tools is composed by the
//! controller; this crate never imports a session, a provider or a tool.
//!
//! Robustness contract: every state change of a run is one SQLite
//! transaction. External effects are at-least-once when they are replay
//! safe (read only, idempotent, or keyed with the attempt's idempotency key)
//! and at-most-once otherwise: an attempt whose effect is unknown after a
//! crash or failure pauses the run for a human decision.

pub mod catalog;
pub mod driver;
pub mod duration;
pub mod engine;
pub mod expr;
pub mod spec;
pub mod sqlite;
pub mod store;
pub mod template;
pub mod tools;
pub mod validate;
pub mod worker;

pub use spec::{Document, parse};

pub use validate::validate;

/// The `apiVersion` every definition declares.
pub const API_VERSION: &str = "otto.dev/v1alpha1";
