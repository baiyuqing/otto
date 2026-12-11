//! The immutable identity of one output directory. Rows may be reused only when this
//! manifest exactly matches the current evaluation inputs and runtime settings.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use otto_core::config::resolve::Runtime;
use otto_core::provider::Provider;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::argument_parsing::{Condition, Layer, Options, Variant};
use super::conditions::{AGENT_PROMPT_VERSION, KEEP_RECENT_TOKENS};
use super::items::Item;
use crate::eval_command::model_calls::EvalEnvironment;
use crate::eval_command::output_files::OutputDir;

pub const RUN_MANIFEST_FILE: &str = "run-manifest.json";
pub const OUTPUT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionIdentity {
    pub auto: bool,
    pub hard_input_window: i64,
    pub working_window: i64,
    pub reserve_tokens: i64,
    pub keep_recent_tokens: i64,
}

/// Configuration and source identity shared by every row in one output directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunManifest {
    pub output_schema_version: u32,
    pub run_id: String,
    pub created_at: DateTime<Utc>,
    pub otto_version: String,
    pub provider: String,
    pub provider_profile: String,
    pub provider_connection_sha256: String,
    pub model: String,
    pub thinking: String,
    pub layer: Layer,
    pub conditions: Vec<Condition>,
    pub variants: Vec<Variant>,
    pub items: Vec<String>,
    pub repeat: u32,
    pub judge: bool,
    pub items_version: String,
    pub items_sha256: String,
    pub labels_version: String,
    pub labels_sha256: String,
    pub agent_prompt_version: String,
    pub proposal_prompt_version: String,
    pub judge_prompt_version: String,
    pub layer_two_judge_prompt_version: String,
    pub compaction: CompactionIdentity,
}

impl RunManifest {
    pub fn candidate<P: Provider + Clone + Send + Sync>(
        env: &Arc<EvalEnvironment<P>>,
        options: &Options,
        items: &[Item],
        run_id: String,
        created_at: DateTime<Utc>,
    ) -> Self {
        let compaction = env.compaction;
        Self {
            output_schema_version: OUTPUT_SCHEMA_VERSION,
            run_id,
            created_at,
            otto_version: otto_runtime::VERSION.to_owned(),
            provider: env.provider_name.clone(),
            provider_profile: env.provider_profile.clone(),
            provider_connection_sha256: env.provider_connection_sha256.clone(),
            model: env.profile_model.clone(),
            thinking: env.thinking.clone(),
            layer: options.layer,
            conditions: options.conditions.clone(),
            variants: options.variants.clone(),
            items: items.iter().map(|item| item.name.clone()).collect(),
            repeat: options.repeat,
            judge: options.judge,
            items_version: super::items::ITEMS_VERSION.to_owned(),
            items_sha256: sha256_hex(super::items::embedded_source()),
            labels_version: otto_runtime::memory::proposals::evaluation::DATASET_VERSION.to_owned(),
            labels_sha256: sha256_hex(super::layer_two::embedded_source()),
            agent_prompt_version: AGENT_PROMPT_VERSION.to_owned(),
            proposal_prompt_version: otto_runtime::memory::proposals::PROMPT_VERSION.to_owned(),
            judge_prompt_version: super::judging::JUDGE_PROMPT_VERSION.to_owned(),
            layer_two_judge_prompt_version: super::judging::LAYER_TWO_JUDGE_PROMPT_VERSION
                .to_owned(),
            compaction: CompactionIdentity {
                auto: false,
                hard_input_window: compaction.hard_input_window,
                working_window: compaction.working_window,
                reserve_tokens: compaction.reserve_tokens,
                keep_recent_tokens: KEEP_RECENT_TOKENS,
            },
        }
    }
}

/// Loads an existing compatible manifest or writes the first manifest of an empty directory.
pub fn load_or_create(out: &OutputDir, candidate: &RunManifest) -> Result<RunManifest, String> {
    let mut candidate = out.redacted_clone(candidate)?;
    if out.exists(RUN_MANIFEST_FILE) {
        let existing: RunManifest = out.read_json(RUN_MANIFEST_FILE)?;
        candidate.run_id.clone_from(&existing.run_id);
        candidate.created_at = existing.created_at;
        if existing != candidate {
            let fields = differing_fields(&existing, &candidate)?;
            return Err(format!(
                "output directory belongs to an incompatible evaluation run (changed: {}); use a new --out directory",
                fields.join(", ")
            ));
        }
        return Ok(existing);
    }
    if !out.is_empty_except_writer_lease()? {
        return Err(
            "output directory is not empty and has no run-manifest.json; use a new --out directory"
                .into(),
        );
    }
    out.write_json(RUN_MANIFEST_FILE, &candidate)?;
    Ok(candidate)
}

fn differing_fields(first: &RunManifest, second: &RunManifest) -> Result<Vec<String>, String> {
    let first = serde_json::to_value(first).map_err(|error| format!("encode manifest: {error}"))?;
    let second =
        serde_json::to_value(second).map_err(|error| format!("encode manifest: {error}"))?;
    let (Some(first), Some(second)) = (first.as_object(), second.as_object()) else {
        return Err("encode manifest: expected objects".into());
    };
    Ok(first
        .iter()
        .filter(|(key, value)| second.get(*key) != Some(*value))
        .map(|(key, _)| key.clone())
        .collect())
}

pub fn provider_connection_sha256(runtime: &Runtime) -> String {
    let identity = serde_json::json!({
        "provider_name": runtime.provider_name,
        "provider_type": runtime.provider_type,
        "base_url": runtime.base_url,
        "api_version": runtime.api_version,
        "workspace_id_env": runtime.workspace_id_env,
        "workspace_id": runtime.workspace_id,
    });
    sha256_hex(&identity.to_string())
}

fn sha256_hex(text: &str) -> String {
    use std::fmt::Write as _;

    let digest = Sha256::digest(text.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut hex, "{byte:02x}").expect("writing to a string cannot fail");
    }
    hex
}
