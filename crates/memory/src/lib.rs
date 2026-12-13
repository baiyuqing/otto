//! The host side of the memory service: the admission client, the content
//! guard, the workspace scope rule and the memory tools in [`tool`].

pub mod client;
pub mod contracts;
pub mod guard;
pub mod scope;
pub mod tool;

pub use contracts::*;
