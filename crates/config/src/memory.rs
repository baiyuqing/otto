//! The `[memory]` table and its resolution.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::ConfigError;

const DEFAULT_MEMORY_RECALL_TOKENS: i64 = 2000;
const DEFAULT_MEMORY_MAX_RESULTS: i64 = 12;

/// The recall budget and page size a request may ask for. Hardcoded rather
/// than imported from `otto_memory` because otto-core cannot depend on the
/// native crate.
const MAX_TOKEN_BUDGET: i64 = 8192;
const MAX_RECALL_RECORDS: i64 = 64;

/// The `[memory]` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    pub enabled: Option<bool>,
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub required: bool,
    pub recall_tokens: Option<i64>,
    pub max_results: Option<i64>,
    #[serde(default)]
    pub require_encryption: bool,
    #[serde(default)]
    pub workspace_ids: HashMap<String, String>,
}

/// The resolved `[memory]` configuration for one process.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemoryRuntime {
    pub enabled: bool,
    pub backend: String,
    pub required: bool,
    pub recall_tokens: i64,
    pub max_results: i64,
    pub require_encryption: bool,
    pub workspace_ids: HashMap<String, String>,
}

impl MemoryRuntime {
    /// The package name when `backend` is `plugin:<name>`. `None` when no
    /// memory backend is configured.
    pub fn plugin_package(&self) -> Option<&str> {
        self.backend.strip_prefix("plugin:")
    }
}

/// The same rule as `otto_plugin::package::valid_name`; otto-core cannot
/// depend on the native crate.
fn valid_plugin_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'.' || *b == b'-')
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && !name.contains("--")
        && !name.contains("..")
}

/// Resolves `[memory]`. `backend` is empty (no memory) or `plugin:<package>`.
pub fn resolve_memory(file: &super::File) -> Result<MemoryRuntime, ConfigError> {
    let enabled = file.memory.enabled.unwrap_or(true);

    let backend = file.memory.backend.clone();
    if !backend.is_empty() {
        match backend.strip_prefix("plugin:") {
            Some(name) if valid_plugin_name(name) => {}
            _ => {
                return Err(ConfigError::new("memory backend must be plugin:<package>"));
            }
        }
    }

    let recall_tokens = match file.memory.recall_tokens {
        Some(value) if value <= 0 => {
            return Err(ConfigError::new(
                "invalid memory recall_tokens: must be greater than zero",
            ));
        }
        Some(value) if value > MAX_TOKEN_BUDGET => {
            return Err(ConfigError::new(format!(
                "invalid memory recall_tokens: must be at most {MAX_TOKEN_BUDGET}"
            )));
        }
        Some(value) => value,
        None => DEFAULT_MEMORY_RECALL_TOKENS,
    };

    let max_results = match file.memory.max_results {
        Some(value) if value <= 0 => {
            return Err(ConfigError::new(
                "invalid memory max_results: must be greater than zero",
            ));
        }
        Some(value) if value > MAX_RECALL_RECORDS => {
            return Err(ConfigError::new(format!(
                "invalid memory max_results: must be at most {MAX_RECALL_RECORDS}"
            )));
        }
        Some(value) => value,
        None => DEFAULT_MEMORY_MAX_RESULTS,
    };

    Ok(MemoryRuntime {
        enabled,
        backend,
        required: file.memory.required,
        recall_tokens,
        max_results,
        require_encryption: file.memory.require_encryption,
        workspace_ids: file.memory.workspace_ids.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::File;

    #[test]
    fn resolves_defaults_with_no_backend() {
        let runtime = resolve_memory(&File::default()).expect("resolve");
        assert!(runtime.enabled);
        assert_eq!(runtime.backend, "");
        assert_eq!(runtime.plugin_package(), None);
        assert_eq!(runtime.recall_tokens, 2000);
        assert_eq!(runtime.max_results, 12);
        assert!(runtime.workspace_ids.is_empty());
    }

    #[test]
    fn applies_toml_overrides() {
        let mut file = File::default();
        file.memory.enabled = Some(false);
        file.memory.backend = "plugin:x".into();
        file.memory.required = true;
        file.memory.recall_tokens = Some(500);
        file.memory.max_results = Some(3);
        file.memory.require_encryption = true;
        file.memory
            .workspace_ids
            .insert("/old/path".into(), "stable-id".into());

        let runtime = resolve_memory(&file).expect("resolve");
        assert!(!runtime.enabled);
        assert!(runtime.required);
        assert_eq!(runtime.recall_tokens, 500);
        assert_eq!(runtime.max_results, 3);
        assert!(runtime.require_encryption);
        assert_eq!(
            runtime.workspace_ids.get("/old/path"),
            Some(&"stable-id".to_string())
        );
    }

    #[test]
    fn rejects_every_backend_that_is_not_a_plugin() {
        for name in ["files", "turso", "sqlite", "remote", "postgres"] {
            let mut file = File::default();
            file.memory.backend = name.into();
            let err = resolve_memory(&file).unwrap_err();
            assert_eq!(
                err.to_string(),
                "memory backend must be plugin:<package>",
                "{name}"
            );
        }
    }

    #[test]
    fn removed_keys_are_unknown_fields() {
        for text in [
            "[memory]\nauto_learn_project = false\n",
            "[memory.turso]\nbusy_timeout = \"10s\"\n",
            "[memory.sqlite]\npath = \"x\"\n",
        ] {
            assert!(toml::from_str::<File>(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_plugin_backend_names_its_package() {
        let mut file = File::default();
        file.memory.backend = "plugin:x".into();
        let runtime = resolve_memory(&file).expect("resolve");
        assert_eq!(runtime.backend, "plugin:x");
        assert_eq!(runtime.plugin_package(), Some("x"));
    }

    #[test]
    fn rejects_invalid_plugin_backends() {
        for value in [
            "plugin:",
            "plugin:Bad_Name",
            "plugin:a--b",
            "plugin:-a",
            "plugin",
            "plugin:x/y",
        ] {
            let mut file = File::default();
            file.memory.backend = value.into();
            let err = resolve_memory(&file).unwrap_err();
            assert!(
                err.to_string().contains("plugin:<package>"),
                "{value}: {err}"
            );
        }
    }

    #[test]
    fn rejects_non_positive_recall_tokens() {
        let mut file = File::default();
        file.memory.recall_tokens = Some(0);
        let err = resolve_memory(&file).unwrap_err();
        assert!(err.to_string().contains("recall_tokens"), "{err}");
    }

    #[test]
    fn rejects_non_positive_max_results() {
        let mut file = File::default();
        file.memory.max_results = Some(-1);
        let err = resolve_memory(&file).unwrap_err();
        assert!(err.to_string().contains("max_results"), "{err}");
    }

    #[test]
    fn rejects_recall_tokens_above_ceiling() {
        let mut file = File::default();
        file.memory.recall_tokens = Some(MAX_TOKEN_BUDGET + 1);
        let err = resolve_memory(&file).unwrap_err();
        assert!(err.to_string().contains("recall_tokens"), "{err}");
    }

    #[test]
    fn rejects_max_results_above_ceiling() {
        let mut file = File::default();
        file.memory.max_results = Some(MAX_RECALL_RECORDS + 1);
        let err = resolve_memory(&file).unwrap_err();
        assert!(err.to_string().contains("max_results"), "{err}");
    }

    #[test]
    fn plugin_backend_names_may_contain_digits_dots_and_single_hyphens() {
        for name in ["a.b", "a-b", "memory-store.v2", "x9"] {
            let mut file = File::default();
            file.memory.backend = format!("plugin:{name}");
            let runtime = resolve_memory(&file).expect(name);
            assert_eq!(runtime.plugin_package(), Some(name));
        }
    }

    #[test]
    fn recall_tokens_and_max_results_accept_their_ceilings() {
        let mut file = File::default();
        file.memory.recall_tokens = Some(8192);
        file.memory.max_results = Some(64);
        let runtime = resolve_memory(&file).expect("the ceilings are inclusive");
        assert_eq!(runtime.recall_tokens, 8192);
        assert_eq!(runtime.max_results, 64);
    }
}
