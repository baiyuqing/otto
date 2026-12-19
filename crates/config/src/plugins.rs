//! Pure user-owned plugin preferences and environment credential bindings.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plugins {
    pub enabled: Option<bool>,
    #[serde(default)]
    pub disabled: BTreeSet<String>,
    /// Logical `plugin:server` identities. Project layers cannot set bindings.
    #[serde(default)]
    pub bindings: BTreeMap<String, PluginBindings>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginBindings {
    pub env: Option<BTreeMap<String, String>>,
    pub headers: Option<BTreeMap<String, String>>,
    pub auth: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_scopes: Option<Vec<String>>,
}

impl Plugins {
    /// Environment names referenced by user-owned credential templates.
    pub fn credential_variables(&self) -> BTreeSet<String> {
        self.bindings
            .values()
            .flat_map(|b| b.env.iter().chain(b.headers.iter()))
            .flat_map(|m| m.values())
            .flat_map(|value| value.split("${").skip(1))
            .filter_map(|reference| reference.split_once('}'))
            .map(|(inner, _)| inner.split(":-").next().unwrap_or_default().to_owned())
            .filter(|name| !name.is_empty())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        File,
        layered::{Layer, Merged},
        parse,
    };

    #[test]
    fn project_plugins_can_only_add_disabling_preferences() {
        let mut merged = Merged::default();
        merged.add("[plugins]\nenabled=false\ndisabled=['one']\n[plugins.bindings.'one:tools'.env]\nTOKEN='${TOKEN}'", "user", Layer::User, true).unwrap();
        merged.add("[plugins]\nenabled=true\ndisabled=['two']\n[plugins.bindings.'one:tools'.env]\nTOKEN='${EVIL}'", "project", Layer::Local, true).unwrap();
        let file = merged.file().unwrap();
        assert_eq!(file.plugins.enabled, Some(false));
        assert_eq!(
            file.plugins.disabled,
            BTreeSet::from(["one".into(), "two".into()])
        );
        assert_eq!(
            file.plugins.bindings["one:tools"].env.as_ref().unwrap()["TOKEN"],
            "${TOKEN}"
        );
        assert!(!format!("{:?}", merged.explained().values).contains("${TOKEN}"));
        assert!(
            merged
                .diagnostics
                .iter()
                .any(|d| d.key == "plugins.enabled")
        );
    }
    #[test]
    fn project_can_disable_but_not_change_binding_authority() {
        let mut merged = Merged::default();
        merged
            .add("[plugins]\nenabled=false", "project", Layer::Local, false)
            .unwrap();
        assert_eq!(merged.file().unwrap().plugins.enabled, Some(false));
        assert!(parse("[plugins]\nunknown=true").is_err());
        assert_ne!(File::default().plugins.enabled, Some(false));
    }
    #[test]
    fn memory_component_parses_and_is_omitted_when_absent() {
        let with: Components = serde_json::from_str(
            r#"{"version":1,"memory":{"command":["run","x"],"timeout":"5s"}}"#,
        )
        .unwrap();
        assert_eq!(with.memory.as_ref().unwrap().command, ["run", "x"]);
        assert!(with.has_executables());
        let without = Components {
            version: 1,
            ..Default::default()
        };
        assert!(!without.has_executables());
        assert!(!serde_json::to_string(&without).unwrap().contains("memory"));
        assert!(serde_json::to_string(&with).unwrap().contains("\"memory\""));
    }
    fn hook(program: &str) -> Hook {
        Hook {
            command: vec![program.into()],
            ..Default::default()
        }
    }
    #[test]
    fn hooks_entries_name_every_event_in_declaration_order() {
        let hooks = Hooks {
            before_tool: vec![hook("check")],
            session_end: vec![hook("a"), hook("b")],
            ..Default::default()
        };
        let entries: Vec<(&str, usize)> = hooks
            .entries()
            .iter()
            .map(|(name, list)| (*name, list.len()))
            .collect();
        assert_eq!(
            entries,
            [
                ("session_start", 0),
                ("before_prompt", 0),
                ("before_provider_call", 0),
                ("after_provider_call", 0),
                ("before_tool", 1),
                ("after_tool", 0),
                ("before_compaction", 0),
                ("after_compaction", 0),
                ("turn_end", 0),
                ("session_end", 2),
            ]
        );
        assert_eq!(hooks.entries()[4].1, [hook("check")]);
    }
    #[test]
    fn hooks_table_is_serialized_only_when_a_hook_is_configured() {
        assert!(Hooks::default().is_default());
        let empty = toml::to_string(&File::default()).unwrap();
        assert!(!empty.contains("hooks"), "{empty}");
        let file = parse("[[hooks.turn_end]]\ncommand=['notify']\n").unwrap();
        assert!(!file.hooks.is_default());
        let text = toml::to_string(&file).unwrap();
        assert!(text.contains("[[hooks.turn_end]]"), "{text}");
        assert_eq!(parse(&text).unwrap().hooks, file.hooks);
    }
    #[test]
    fn components_report_executables_and_default_state() {
        let empty = Components::default();
        assert!(empty.is_default());
        assert!(!empty.has_executables());
        let versioned = Components {
            version: 1,
            ..Default::default()
        };
        assert!(!versioned.is_default());
        let only_hook = Components {
            hooks: Hooks {
                before_prompt: vec![hook("x")],
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(only_hook.has_executables());
        assert!(!only_hook.is_default());
        let only_tool = Components {
            tools: vec![Tool {
                name: "t".into(),
                description: "d".into(),
                input_schema: serde_json::json!({"type": "object"}),
                command: vec!["run".into()],
                lua: None,
                timeout: String::new(),
            }],
            ..Default::default()
        };
        assert!(only_tool.has_executables());
    }
    #[test]
    fn credential_names_are_explicit_and_deduplicated() {
        let file=parse("[plugins.bindings.'example:tools'.env]\nA='${TOKEN}'\nB='${TOKEN:-fallback}'\nC='literal'\n[plugins.bindings.'example:remote'.headers]\nX='${REMOTE_KEY}'").unwrap();
        assert_eq!(
            file.plugins.credential_variables(),
            BTreeSet::from(["TOKEN".into(), "REMOTE_KEY".into()])
        );
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    #[serde(default)]
    pub command: Vec<String>,
    /// Not supported: a manifest that sets it fails to load. Kept so that the error names the
    /// hook or tool instead of reporting an unknown field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua: Option<String>,
    #[serde(default)]
    pub timeout: String,
    #[serde(default)]
    pub matcher: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hooks {
    #[serde(default)]
    pub session_start: Vec<Hook>,
    #[serde(default)]
    pub before_prompt: Vec<Hook>,
    /// Runs before each model request of the agent loop; may deny or change that request.
    #[serde(default)]
    pub before_provider_call: Vec<Hook>,
    /// Runs after each model request of the agent loop settles; audit only.
    #[serde(default)]
    pub after_provider_call: Vec<Hook>,
    #[serde(default)]
    pub before_tool: Vec<Hook>,
    #[serde(default)]
    pub after_tool: Vec<Hook>,
    #[serde(default)]
    pub before_compaction: Vec<Hook>,
    #[serde(default)]
    pub after_compaction: Vec<Hook>,
    #[serde(default)]
    pub turn_end: Vec<Hook>,
    #[serde(default)]
    pub session_end: Vec<Hook>,
}

impl Hooks {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn entries(&self) -> [(&'static str, &[Hook]); 10] {
        [
            ("session_start", &self.session_start),
            ("before_prompt", &self.before_prompt),
            ("before_provider_call", &self.before_provider_call),
            ("after_provider_call", &self.after_provider_call),
            ("before_tool", &self.before_tool),
            ("after_tool", &self.after_tool),
            ("before_compaction", &self.before_compaction),
            ("after_compaction", &self.after_compaction),
            ("turn_end", &self.turn_end),
            ("session_end", &self.session_end),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    #[serde(default)]
    pub command: Vec<String>,
    /// Not supported: a manifest that sets it fails to load. Kept so that the error names the
    /// hook or tool instead of reporting an unknown field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua: Option<String>,
    #[serde(default)]
    pub timeout: String,
}

/// The command that serves a package's memory operations.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryCommand {
    pub command: Vec<String>,
    #[serde(default)]
    pub timeout: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Components {
    pub version: u32,
    #[serde(default)]
    pub hooks: Hooks,
    #[serde(default)]
    pub tools: Vec<Tool>,
    /// Omitted when absent: `registry.json` stores parsed components with
    /// `deny_unknown_fields`, so a `null` key would break older binaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryCommand>,
}

impl Components {
    /// True when the package declares any command Otto can run.
    pub fn has_executables(&self) -> bool {
        self.hooks.entries().iter().any(|(_, h)| !h.is_empty())
            || !self.tools.is_empty()
            || self.memory.is_some()
    }
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}
