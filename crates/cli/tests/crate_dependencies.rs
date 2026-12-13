//! Crate dependency direction test.
//!
//! Every workspace crate has a layer number in [`LAYERS`]. A production
//! dependency (`[dependencies]`, `[build-dependencies]` and the
//! `[target.*.dependencies]` and `[target.*.build-dependencies]` tables) on
//! another workspace crate must point to a strictly lower layer. Dev-dependencies
//! are not checked. Workspace members come from `[workspace] members` in the
//! root `Cargo.toml`, so the test does not depend on the directory depth of a
//! crate.
//!
//! `otto-faults` is test support and has no layer. A production dependency on
//! it must be `optional = true` and enabled only by a feature named in
//! [`FAULTS_FEATURES`]. Its own dependencies must point to layer
//! [`FAULTS_MAX_DEPENDENCY_LAYER`] or lower.
//!
//! The layer table and the rule are described in `docs/code-organization.md`
//! (section "Crate dependency direction test"). The test fails when a member is
//! missing from the table, when a table entry is not a member, or when an edge
//! breaks the rule.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Crate name and layer. A crate depends only on crates in lower layers.
const LAYERS: &[(&str, u8)] = &[
    ("otto-core", 0),
    ("otto-fs", 0),
    ("otto-http-transport", 0),
    ("otto-model-catalog", 0),
    ("otto-process", 0),
    ("otto-random", 0),
    ("otto-storage", 0),
    ("otto-deadline", 1),
    ("otto-redact", 1),
    ("otto-transcript", 1),
    ("otto-turn-limits", 1),
    ("otto-workspace", 1),
    ("otto-auth", 2),
    ("otto-config", 2),
    ("otto-context-estimate", 2),
    ("otto-log", 2),
    ("otto-sandbox", 2),
    ("otto-compaction", 3),
    ("otto-config-store", 3),
    ("otto-provider", 3),
    ("otto-agent", 4),
    ("otto-events", 5),
    ("otto-herdr", 5),
    ("otto-usage", 5),
    ("otto-session", 6),
    ("otto-transcript-view", 6),
    ("otto-approval", 7),
    ("otto-tool", 8),
    ("otto-delivery", 9),
    ("otto-file-tools", 9),
    ("otto-mcp", 9),
    ("otto-memory", 9),
    ("otto-model-tools", 9),
    ("otto-schedule", 9),
    ("otto-session-tools", 9),
    ("otto-shell-tool", 9),
    ("otto-web-tools", 9),
    ("otto-skill", 10),
    ("otto-plugin", 11),
    ("otto-subagent", 12),
    ("otto-assembly", 13),
    ("otto-controller", 14),
    ("otto-http-client", 15),
    ("otto-http-server", 15),
    ("otto-acp", 16),
    ("otto-tui", 16),
    ("otto-cli", 17),
];

/// The test-support crate. It is outside the layer table.
const FAULTS: &str = "otto-faults";

/// Highest layer a dependency of `otto-faults` may have.
const FAULTS_MAX_DEPENDENCY_LAYER: u8 = 1;

/// Crates that may depend on `otto-faults` in a production section, and the
/// only features of that crate that may enable the optional dependency.
const FAULTS_FEATURES: &[(&str, &[&str])] = &[("otto-assembly", &["fault-injection"])];

const DEPENDENCY_TABLES: &[&str] = &["dependencies", "build-dependencies"];

/// One workspace member reduced to what the rule reads.
struct Manifest {
    name: String,
    /// Production dependencies: real crate name and the dependency spec.
    dependencies: Vec<(String, toml::Value)>,
    /// `[features]`: feature name and the entries it enables.
    features: BTreeMap<String, Vec<String>>,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| {
            std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|text| {
                text.parse::<toml::Table>()
                    .is_ok_and(|t| t.contains_key("workspace"))
            })
        })
        .expect("workspace root above the crate")
        .to_path_buf()
}

fn parse(path: &Path) -> toml::Table {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read {path:?}: {error}"))
        .parse()
        .unwrap_or_else(|error| panic!("parse {path:?}: {error}"))
}

fn read_manifest(path: &Path) -> Manifest {
    let table = parse(path);
    let name = table["package"]["name"]
        .as_str()
        .expect("package.name")
        .to_owned();
    let mut sections: Vec<&toml::Table> = Vec::new();
    for key in DEPENDENCY_TABLES {
        sections.extend(table.get(*key).and_then(|v| v.as_table()));
    }
    for target in table
        .get("target")
        .and_then(|v| v.as_table())
        .into_iter()
        .flat_map(|t| t.values())
    {
        for key in DEPENDENCY_TABLES {
            sections.extend(target.get(*key).and_then(|v| v.as_table()));
        }
    }
    let dependencies = sections
        .into_iter()
        .flatten()
        .map(|(key, spec)| {
            // `package = "real-name"` renames the dependency key.
            let real = spec.get("package").and_then(|p| p.as_str()).unwrap_or(key);
            (real.to_owned(), spec.clone())
        })
        .collect();
    let features = table
        .get("features")
        .and_then(|v| v.as_table())
        .into_iter()
        .flatten()
        .map(|(feature, entries)| {
            let entries = entries.as_array().expect("feature is an array");
            (
                feature.clone(),
                entries
                    .iter()
                    .map(|e| e.as_str().expect("feature entry").to_owned())
                    .collect(),
            )
        })
        .collect();
    Manifest {
        name,
        dependencies,
        features,
    }
}

fn workspace_manifests() -> Vec<Manifest> {
    let root = workspace_root();
    let table = parse(&root.join("Cargo.toml"));
    table["workspace"]["members"]
        .as_array()
        .expect("workspace.members is an array")
        .iter()
        .map(|member| {
            read_manifest(
                &root
                    .join(member.as_str().expect("member is a string"))
                    .join("Cargo.toml"),
            )
        })
        .collect()
}

/// Features of `manifest` that enable the dependency `dep`: `dep:<dep>`,
/// `<dep>` and `<dep>/<feature>` or `<dep>?/<feature>`.
fn enabling_features<'a>(manifest: &'a Manifest, dep: &str) -> Vec<&'a str> {
    manifest
        .features
        .iter()
        .filter(|(_, entries)| {
            entries.iter().any(|entry| {
                entry == &format!("dep:{dep}")
                    || entry == dep
                    || entry.starts_with(&format!("{dep}/"))
                    || entry.starts_with(&format!("{dep}?/"))
            })
        })
        .map(|(feature, _)| feature.as_str())
        .collect()
}

/// Rule violations of `manifests` against `layers`, one message each.
fn violations(
    manifests: &[Manifest],
    layers: &[(&str, u8)],
    faults_features: &[(&str, &[&str])],
) -> Vec<String> {
    let layer = |name: &str| layers.iter().find(|(n, _)| *n == name).map(|(_, l)| *l);
    let mut found = Vec::new();
    for (name, _) in layers {
        if !manifests.iter().any(|m| m.name == *name) {
            found.push(format!(
                "layer table entry `{name}` is not a workspace member"
            ));
        }
    }
    for manifest in manifests {
        let from = manifest.name.as_str();
        if from != FAULTS && layer(from).is_none() {
            found.push(format!(
                "workspace member `{from}` has no layer; add it to LAYERS"
            ));
            continue;
        }
        for (dep, spec) in &manifest.dependencies {
            if !manifests.iter().any(|m| m.name == *dep) {
                continue; // an external crate
            }
            if dep == FAULTS {
                found.extend(faults_dependency_problem(manifest, spec, faults_features));
                continue;
            }
            let Some(to_layer) = layer(dep) else {
                found.push(format!(
                    "`{from}` depends on workspace member `{dep}`, which has no layer"
                ));
                continue;
            };
            if from == FAULTS {
                if to_layer > FAULTS_MAX_DEPENDENCY_LAYER {
                    found.push(format!(
                        "`{FAULTS}` depends on `{dep}` (layer {to_layer}); its dependencies must be in layer {FAULTS_MAX_DEPENDENCY_LAYER} or lower"
                    ));
                }
                continue;
            }
            let from_layer = layer(from).expect("checked above");
            if to_layer >= from_layer {
                found.push(format!(
                    "`{from}` (layer {from_layer}) depends on `{dep}` (layer {to_layer}); a production dependency must point to a lower layer"
                ));
            }
        }
    }
    found
}

fn faults_dependency_problem(
    manifest: &Manifest,
    spec: &toml::Value,
    faults_features: &[(&str, &[&str])],
) -> Option<String> {
    let from = manifest.name.as_str();
    if from == FAULTS {
        return None;
    }
    let allowed = faults_features
        .iter()
        .find(|(name, _)| *name == from)
        .map(|(_, features)| *features);
    let Some(allowed) = allowed else {
        return Some(format!(
            "`{from}` has a production dependency on `{FAULTS}` (test support, no layer) and is not in FAULTS_FEATURES"
        ));
    };
    if spec.get("optional").and_then(|o| o.as_bool()) != Some(true) {
        return Some(format!(
            "`{from}` depends on `{FAULTS}` in a production section without `optional = true`"
        ));
    }
    let enabling = enabling_features(manifest, FAULTS);
    if enabling.is_empty() {
        return Some(format!(
            "`{from}` has an optional dependency on `{FAULTS}` that no feature enables"
        ));
    }
    let outside: Vec<&str> = enabling
        .into_iter()
        .filter(|feature| !allowed.contains(feature))
        .collect();
    if outside.is_empty() {
        None
    } else {
        Some(format!(
            "`{from}` enables `{FAULTS}` through feature(s) {outside:?}; only {allowed:?} are allowed"
        ))
    }
}

#[test]
fn production_dependencies_point_to_lower_layers() {
    let manifests = workspace_manifests();
    let found = violations(&manifests, LAYERS, FAULTS_FEATURES);
    assert!(
        found.is_empty(),
        "crate dependency direction (docs/code-organization.md):\n{}",
        found.join("\n")
    );
}

fn fixture(name: &str, dependencies: &[(&str, &str)], features: &[(&str, &[&str])]) -> Manifest {
    Manifest {
        name: name.into(),
        dependencies: dependencies
            .iter()
            .map(|(dep, spec)| {
                (
                    dep.to_string(),
                    format!("x = {spec}").parse::<toml::Table>().unwrap()["x"].clone(),
                )
            })
            .collect(),
        features: features
            .iter()
            .map(|(feature, entries)| {
                (
                    feature.to_string(),
                    entries.iter().map(|e| e.to_string()).collect(),
                )
            })
            .collect(),
    }
}

#[test]
fn fixtures_prove_forbidden_edges_are_detected() {
    let layers = [("a", 0), ("b", 1), ("c", 1)];
    let allow: &[(&str, &[&str])] = &[("b", &["fault-injection"])];
    let check = |manifests: Vec<Manifest>| violations(&manifests, &layers, allow);
    let plain = |name| fixture(name, &[], &[]);

    assert!(
        check(vec![
            plain("a"),
            fixture("b", &[("a", "{}")], &[]),
            plain("c")
        ])
        .is_empty()
    );
    // Upward and same-layer edges name the crate, the dependency and both layers.
    let upward = check(vec![
        fixture("a", &[("b", "{}")], &[]),
        plain("b"),
        plain("c"),
    ]);
    assert_eq!(upward.len(), 1);
    assert!(
        upward[0].contains("`a` (layer 0) depends on `b` (layer 1)"),
        "{upward:?}"
    );
    assert_eq!(
        check(vec![
            plain("a"),
            fixture("b", &[("c", "{}")], &[]),
            plain("c")
        ])
        .len(),
        1
    );
    // A member without a layer and a table entry without a member.
    assert!(check(vec![plain("a"), plain("b")])[0].contains("`c` is not a workspace member"));
    assert_eq!(
        check(vec![plain("a"), plain("b"), plain("c"), plain("d")]).len(),
        1
    );
    // otto-faults: only optional, only through an allowlisted feature, only from an allowed crate.
    let faults = || plain(FAULTS);
    let base = || vec![plain("a"), plain("c"), faults()];
    let with = |b: Manifest| {
        let mut all = base();
        all.push(b);
        check(all)
    };
    let ok = fixture(
        "b",
        &[(FAULTS, "{ optional = true }")],
        &[("fault-injection", &["dep:otto-faults"])],
    );
    assert!(with(ok).is_empty());
    let required = fixture(
        "b",
        &[(FAULTS, "{}")],
        &[("fault-injection", &["dep:otto-faults"])],
    );
    assert_eq!(with(required).len(), 1);
    let wrong_feature = fixture(
        "b",
        &[(FAULTS, "{ optional = true }")],
        &[("other", &["dep:otto-faults"])],
    );
    assert_eq!(with(wrong_feature).len(), 1);
    let unenabled = fixture("b", &[(FAULTS, "{ optional = true }")], &[]);
    assert_eq!(with(unenabled).len(), 1);
    let mut all = base();
    all.push(plain("b"));
    all[0] = fixture(
        "a",
        &[(FAULTS, "{ optional = true }")],
        &[("fault-injection", &["dep:otto-faults"])],
    );
    assert_eq!(check(all).len(), 1);
    // otto-faults depends only on layer 1 or lower.
    let low = vec![
        plain("a"),
        plain("b"),
        plain("c"),
        fixture(FAULTS, &[("b", "{}")], &[]),
    ];
    assert!(check(low).is_empty());
    let layers = [("a", 0), ("b", 2)];
    let high = vec![plain("a"), plain("b"), fixture(FAULTS, &[("b", "{}")], &[])];
    assert_eq!(violations(&high, &layers, allow).len(), 1);
}
