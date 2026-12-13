//! Tool adapters that still live here: the MCP tool adapter (`mcp`), the
//! `skill` tool and the memory service tools. The `Tool` trait, the registry
//! and the built-in tools are in the `otto-tool` crate.

pub mod mcp;
pub mod memory_service;
pub mod skill;
