//! Extension adapters: plugins (installable packages of skills and MCP
//! servers), skills (instruction documents the model loads on demand) and the
//! memory service client, plus the `Tool` adapters that present skills and
//! memory to the model.
//!
//! This crate owns the plugin lifecycle (install, trust, disable, remove),
//! the skill catalog and loader, the memory service wire client and guard,
//! and the `skill` and memory tools in [`tool`]. The runtime composition that
//! connects plugin MCP servers and wires these tools into a session is in
//! `otto-application`.

pub mod memory;
pub mod plugin;
#[cfg(any(test, feature = "test-support"))]
pub mod plugin_package;
pub mod skill;
pub mod tool;
