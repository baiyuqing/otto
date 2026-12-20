//! Crate dependency direction test.
//!
//! [`LAYERS`] lists the seven named layers from the bottom up, each with its
//! crates. A production dependency (`[dependencies]`, `[build-dependencies]`
//! and the `[target.*.dependencies]` and `[target.*.build-dependencies]`
//! tables) on another workspace crate must point to a lower layer or to the
//! same layer. Dependencies inside one layer cannot form a cycle because Cargo
//! rejects cycles. Dev-dependencies are not checked. Workspace members come
//! from `[workspace] members` in the root `Cargo.toml`, so the test does not
//! depend on the directory depth of a crate. Every member is listed in exactly
//! one layer, and every listed crate is a member.
//!
//! `otto-faults` is test support and has no layer. A production dependency on
//! it must be `optional = true` and enabled only by a feature named in
//! [`FAULTS_FEATURES`]. Its own dependencies must be in layer
//! [`FAULTS_MAX_DEPENDENCY_LAYER`] or lower.
//!
//! The test also reads `docs/development/architecture.md` and checks that the
//! document and [`LAYERS`] agree. The document has one summary table whose
//! header row is `| Layer | Crates |`, followed by a separator row and one
//! row per layer in bottom-up order. The first cell is the layer name in
//! plain text. The second cell lists the crates of the layer, each written as
//! `otto-x` in backticks and separated by commas. The table ends at the first
//! line that does not start with `|`. Only backticked text in the second cell
//! counts, so prose in that cell is ignored. The layer names, their order and
//! the set of crates in each layer must equal [`LAYERS`]. Any other table in
//! the document is ignored.
//!
//! The rule and the layers are described in `docs/development/architecture.md`.
//! The test fails when a member is missing from the layers, when a listed crate
//! is not a member, when a crate is listed twice, when an edge points to a
//! higher layer, or when the document table differs from [`LAYERS`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The layers from the bottom up, each with its crates. A crate depends only
/// on crates in the same layer or in a lower layer.
const LAYERS: &[(&str, &[&str])] = &[
    (
        "base",
        &[
            "otto-fs",
            "otto-process",
            "otto-random",
            "otto-storage",
            "otto-http-transport",
        ],
    ),
    (
        "domain",
        &[
            "otto-core",
            "otto-transcript",
            "otto-redact",
            "otto-turn-limits",
            "otto-model-catalog",
            "otto-deadline",
            "otto-workspace",
            "otto-config",
        ],
    ),
    (
        "agent",
        &[
            "otto-context-estimate",
            "otto-compaction",
            "otto-agent",
            "otto-events",
            "otto-transcript-view",
        ],
    ),
    (
        "infra",
        &[
            "otto-config-store",
            "otto-session",
            "otto-sandbox",
            "otto-provider",
            "otto-auth",
            "otto-usage",
            "otto-log",
            "otto-herdr",
        ],
    ),
    (
        "capabilities",
        &[
            "otto-approval",
            "otto-tool",
            "otto-file-tools",
            "otto-shell-tool",
            "otto-web-tools",
            "otto-session-tools",
            "otto-model-tools",
            "otto-mcp",
            "otto-skill",
            "otto-memory",
            "otto-plugin",
            "otto-delivery",
            "otto-schedule",
            "otto-subagent",
            "otto-workflow",
        ],
    ),
    ("application", &["otto-assembly", "otto-controller"]),
    (
        "interfaces",
        &[
            "otto-http-server",
            "otto-http-client",
            "otto-acp",
            "otto-tui",
            "otto-cli",
        ],
    ),
];

/// The architecture document that lists the layers.
const ARCHITECTURE_DOC: &str = "docs/development/architecture.md";

/// The test-support crate. It is outside the layers.
const FAULTS: &str = "otto-faults";

/// Highest layer a dependency of `otto-faults` may have. Today it depends on
/// `otto-fs` and `otto-storage`, both in `base`.
const FAULTS_MAX_DEPENDENCY_LAYER: &str = "base";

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

/// Index of the layer that lists `name`, counted from the bottom.
fn layer_index(layers: &[(&str, &[&str])], name: &str) -> Option<usize> {
    layers.iter().position(|(_, crates)| crates.contains(&name))
}

/// Rule violations of `manifests` against `layers`, one message each.
/// `faults_max_layer` names the highest layer `otto-faults` may depend on.
fn violations(
    manifests: &[Manifest],
    layers: &[(&str, &[&str])],
    faults_features: &[(&str, &[&str])],
    faults_max_layer: &str,
) -> Vec<String> {
    let faults_max = layers
        .iter()
        .position(|(layer, _)| *layer == faults_max_layer)
        .unwrap_or_else(|| panic!("unknown layer `{faults_max_layer}` for {FAULTS}"));
    let mut found = Vec::new();
    let mut listed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (layer, crates) in layers {
        for name in *crates {
            listed.entry(name).or_default().push(layer);
        }
    }
    for (name, in_layers) in &listed {
        if in_layers.len() > 1 {
            found.push(format!(
                "`{name}` is listed {} times in LAYERS (layers {in_layers:?}); list it once",
                in_layers.len()
            ));
        }
        if !manifests.iter().any(|m| m.name == *name) {
            found.push(format!("LAYERS entry `{name}` is not a workspace member"));
        }
    }
    for manifest in manifests {
        let from = manifest.name.as_str();
        let from_layer = layer_index(layers, from);
        if from != FAULTS && from_layer.is_none() {
            found.push(format!(
                "workspace member `{from}` is in no layer; add it to LAYERS"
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
            let Some(to_layer) = layer_index(layers, dep) else {
                found.push(format!(
                    "`{from}` depends on workspace member `{dep}`, which is in no layer"
                ));
                continue;
            };
            if from == FAULTS {
                if to_layer > faults_max {
                    found.push(format!(
                        "`{FAULTS}` depends on `{dep}` (layer `{}`); its dependencies must be in layer `{faults_max_layer}` or lower",
                        layers[to_layer].0
                    ));
                }
                continue;
            }
            let from_layer = from_layer.expect("checked above");
            if to_layer > from_layer {
                found.push(format!(
                    "`{from}` (layer `{}`) depends on `{dep}` (layer `{}`); a production dependency must point to the same layer or a lower one",
                    layers[from_layer].0, layers[to_layer].0
                ));
            }
        }
    }
    found
}

/// The layers of the summary table in the architecture document, bottom up:
/// the layer name and the crates in backticks. The format is described in the
/// module documentation.
fn documented_layers(text: &str) -> Result<Vec<(String, Vec<String>)>, String> {
    let cells = |line: &str| -> Vec<String> {
        line.trim()
            .trim_matches('|')
            .split('|')
            .map(|cell| cell.trim().to_owned())
            .collect()
    };
    let mut lines = text.lines();
    let mut headers = 0;
    let mut rows = Vec::new();
    while let Some(line) = lines.next() {
        if cells(line) != ["Layer", "Crates"] || !line.trim_start().starts_with('|') {
            continue;
        }
        headers += 1;
        if headers > 1 {
            return Err("more than one `| Layer | Crates |` table".to_owned());
        }
        lines.next(); // the separator row
        for row in lines
            .by_ref()
            .take_while(|l| l.trim_start().starts_with('|'))
        {
            let cells = cells(row);
            if cells.len() != 2 {
                return Err(format!("table row `{row}` does not have two cells"));
            }
            let crates = cells[1]
                .split('`')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect();
            rows.push((cells[0].clone(), crates));
        }
    }
    if headers == 0 {
        return Err("no `| Layer | Crates |` table".to_owned());
    }
    Ok(rows)
}

/// Differences between the documented layers and `layers`, one message each.
fn layer_table_differences(
    documented: &[(String, Vec<String>)],
    layers: &[(&str, &[&str])],
) -> Vec<String> {
    let mut found = Vec::new();
    let doc_names: Vec<&str> = documented.iter().map(|(name, _)| name.as_str()).collect();
    let names: Vec<&str> = layers.iter().map(|(name, _)| *name).collect();
    if doc_names != names {
        found.push(format!(
            "layers in the document are {doc_names:?}, LAYERS has {names:?} (names and order must match)"
        ));
        return found;
    }
    for ((layer, doc_crates), (_, crates)) in documented.iter().zip(layers) {
        let doc: BTreeSet<&str> = doc_crates.iter().map(String::as_str).collect();
        let code: BTreeSet<&str> = crates.iter().copied().collect();
        if doc_crates.len() != doc.len() {
            found.push(format!(
                "layer `{layer}` lists a crate twice in the document"
            ));
        }
        for name in code.difference(&doc) {
            found.push(format!(
                "`{name}` is in layer `{layer}` in LAYERS but missing from that row of the document table"
            ));
        }
        for name in doc.difference(&code) {
            found.push(format!(
                "`{name}` is in layer `{layer}` in the document table but not in that layer of LAYERS"
            ));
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
fn production_dependencies_point_to_the_same_or_a_lower_layer() {
    let manifests = workspace_manifests();
    let found = violations(
        &manifests,
        LAYERS,
        FAULTS_FEATURES,
        FAULTS_MAX_DEPENDENCY_LAYER,
    );
    assert!(
        found.is_empty(),
        "crate dependency direction ({ARCHITECTURE_DOC}):\n{}",
        found.join("\n")
    );
}

#[test]
fn architecture_document_lists_the_layers_of_the_test() {
    let path = workspace_root().join(ARCHITECTURE_DOC);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {ARCHITECTURE_DOC}: {error}"));
    let documented =
        documented_layers(&text).unwrap_or_else(|error| panic!("{ARCHITECTURE_DOC}: {error}"));
    let found = layer_table_differences(&documented, LAYERS);
    assert!(
        found.is_empty(),
        "{ARCHITECTURE_DOC} and LAYERS differ; update the `| Layer | Crates |` table or LAYERS:\n{}",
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
    let layers: &[(&str, &[&str])] = &[("low", &["a"]), ("high", &["b", "c"])];
    let allow: &[(&str, &[&str])] = &[("b", &["fault-injection"])];
    let check = |manifests: Vec<Manifest>| violations(&manifests, layers, allow, "low");
    let plain = |name| fixture(name, &[], &[]);

    // A downward edge and an edge inside one layer are allowed.
    assert!(
        check(vec![
            plain("a"),
            fixture("b", &[("a", "{}")], &[]),
            plain("c")
        ])
        .is_empty()
    );
    assert!(
        check(vec![
            plain("a"),
            fixture("b", &[("c", "{}")], &[]),
            plain("c")
        ])
        .is_empty()
    );
    // An upward edge names the crate, the dependency and both layers.
    let upward = check(vec![
        fixture("a", &[("b", "{}")], &[]),
        plain("b"),
        plain("c"),
    ]);
    assert_eq!(upward.len(), 1);
    assert!(
        upward[0].contains("`a` (layer `low`) depends on `b` (layer `high`)"),
        "{upward:?}"
    );
    // A member in no layer and a listed crate that is not a member.
    assert!(check(vec![plain("a"), plain("b")])[0].contains("`c` is not a workspace member"));
    let unlisted = check(vec![plain("a"), plain("b"), plain("c"), plain("d")]);
    assert_eq!(unlisted.len(), 1);
    assert!(unlisted[0].contains("`d` is in no layer"), "{unlisted:?}");
    // A crate listed in two layers, or twice in one layer.
    let twice_layers: &[(&str, &[&str])] = &[("low", &["a", "b"]), ("high", &["b", "c"])];
    let all = || vec![plain("a"), plain("b"), plain("c")];
    let twice = violations(&all(), twice_layers, allow, "low");
    assert_eq!(twice.len(), 1);
    assert!(twice[0].contains("`b` is listed 2 times"), "{twice:?}");
    let same_layer: &[(&str, &[&str])] = &[("low", &["a"]), ("high", &["b", "c", "c"])];
    assert_eq!(violations(&all(), same_layer, allow, "low").len(), 1);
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
    // otto-faults depends only on the bound layer or a lower one.
    let low = vec![
        plain("a"),
        plain("b"),
        plain("c"),
        fixture(FAULTS, &[("a", "{}")], &[]),
    ];
    assert!(check(low).is_empty());
    let high = vec![
        plain("a"),
        plain("b"),
        plain("c"),
        fixture(FAULTS, &[("b", "{}")], &[]),
    ];
    let found = check(high);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("(layer `high`)"), "{found:?}");
}

const DOC_TABLE: &str = "\
# Architecture

| Layer | Crates |
| --- | --- |
| base | `otto-fs`, `otto-process` |
| domain | `otto-core` (the ports) |

| Other | Table |
| --- | --- |
| x | `y` |
";

#[test]
fn parser_reads_the_layer_table() {
    let rows = documented_layers(DOC_TABLE).unwrap();
    assert_eq!(
        rows,
        vec![
            (
                "base".to_owned(),
                vec!["otto-fs".to_owned(), "otto-process".to_owned()]
            ),
            ("domain".to_owned(), vec!["otto-core".to_owned()]),
        ]
    );
    assert!(documented_layers("no table here").is_err());
    let two = format!("{DOC_TABLE}\n| Layer | Crates |\n| --- | --- |\n");
    assert!(
        documented_layers(&two)
            .unwrap_err()
            .contains("more than one")
    );
    assert!(
        documented_layers("| Layer | Crates |\n| - | - |\n| a |\n")
            .unwrap_err()
            .contains("two cells")
    );
}

#[test]
fn document_and_layers_must_agree() {
    let layers: &[(&str, &[&str])] = &[
        ("base", &["otto-fs", "otto-process"]),
        ("domain", &["otto-core"]),
    ];
    let documented = documented_layers(DOC_TABLE).unwrap();
    assert!(layer_table_differences(&documented, layers).is_empty());
    // A crate missing from the document row.
    let missing: &[(&str, &[&str])] = &[
        ("base", &["otto-fs", "otto-process", "otto-random"]),
        ("domain", &["otto-core"]),
    ];
    let found = layer_table_differences(&documented, missing);
    assert_eq!(found.len(), 1);
    assert!(
        found[0].contains("`otto-random` is in layer `base` in LAYERS but missing"),
        "{found:?}"
    );
    // A crate in the document that LAYERS does not list there.
    let moved: &[(&str, &[&str])] = &[
        ("base", &["otto-fs"]),
        ("domain", &["otto-core", "otto-process"]),
    ];
    assert_eq!(layer_table_differences(&documented, moved).len(), 2);
    // Different layer names or order.
    let renamed: &[(&str, &[&str])] = &[
        ("domain", &["otto-core"]),
        ("base", &["otto-fs", "otto-process"]),
    ];
    assert!(layer_table_differences(&documented, renamed)[0].contains("names and order"));
}
