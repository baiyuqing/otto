//! Runtime discovery regression: root selection must reach workflow diagnostics.
use super::workflow::{discover_definitions, disk_definitions};
use crate::fixtures;
use crate::workflow::{Attempt, Controller, Executor, RuntimeIdentity, Store};
use otto_platform::deadline::Control;
use std::path::Path;
use std::sync::Arc;

struct NoExecution;

#[async_trait::async_trait]
impl Executor for NoExecution {
    async fn execute(&self, _: Attempt, _: &Control) -> Result<String, String> {
        panic!("workflow listing must not execute an agent")
    }
}

/// The controller catalog consumed by workflow_list, with real runtime roots.
fn listing(builder: &crate::runtime::builder::Builder) -> Arc<Controller> {
    Controller::new(
        Arc::new(Store::open_in_memory()),
        disk_definitions(builder).unwrap(),
        Arc::new(NoExecution),
        builder.workspace_path.clone(),
        Path::new(&builder.workspace_path).join("transcripts"),
        RuntimeIdentity::default(),
        1,
    )
}

fn agent(root: &Path, body: &str) {
    let directory = root.join(".otto/agents/reviewer");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("AGENT.md"), body).unwrap();
}

const VALID: &str = "---\nname: reviewer\ndescription: Review changes\n---\nReview carefully.\n";

#[test]
fn workflow_discovery_reports_trust_without_probing_excluded_agent_definitions() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let home_path = home.path().canonicalize().unwrap();
    let workspace_path = workspace.path().canonicalize().unwrap();
    // A boundary ensures discovery does not depend on this checkout's ancestors.
    std::fs::create_dir(workspace_path.join(".git")).unwrap();
    let mut builder = fixtures::builder(&workspace_path, &workspace_path);
    builder.shared_mut().home = home_path.display().to_string();
    builder
        .shared_mut()
        .environment
        .insert("HOME".into(), home_path.display().to_string());
    builder.shared_mut().config.project_executables = Some(false);
    let workflow_root = workspace_path.join(".otto/workflows");
    std::fs::create_dir_all(&workflow_root).unwrap();
    std::fs::write(workflow_root.join("review.toml"),
        "version = 1\ndescription = 'Review'\n[[steps]]\nid = 'review'\nagent = 'reviewer'\nprompt = 'Review changes'\n").unwrap();
    agent(&workspace_path, VALID);

    let source = listing(&builder);
    let catalog = source.catalog();
    assert!(catalog.definitions().is_empty());
    assert_eq!(
        discover_definitions(&builder).unwrap().diagnostics(),
        catalog.diagnostics()
    );
    let diagnostics = catalog.diagnostics().join("\n");
    assert!(
        diagnostics.contains("references unknown agent \"reviewer\""),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains(
            "project agent directories were not searched because executable trust is missing"
        ),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("this does not establish whether the agent is defined there"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains(&workspace_path.join(".otto/agents").display().to_string()));

    // Changing excluded contents must not affect diagnostics, nor expose a parse warning.
    agent(
        &workspace_path,
        "---\nname: [invalid YAML\n---\nexcluded sentinel",
    );
    assert_eq!(source.catalog().diagnostics(), catalog.diagnostics());
    std::fs::remove_file(workspace_path.join(".otto/agents/reviewer/AGENT.md")).unwrap();
    assert_eq!(source.catalog().diagnostics(), catalog.diagnostics());
    agent(&workspace_path, VALID);

    // A real user fallback wins, and files refresh at the next call on this source.
    agent(
        &home_path,
        &VALID.replace("Review carefully.", "User fallback review."),
    );
    let fallback = source.catalog();
    assert_eq!(
        fallback.definitions().len(),
        1,
        "{:?}",
        fallback.diagnostics()
    );
    assert!(fallback.diagnostics().is_empty());
    let definition = fallback.lookup("review").unwrap();
    assert_eq!(definition.agents[0].body, "User fallback review.");
    std::fs::remove_file(home_path.join(".otto/agents/reviewer/AGENT.md")).unwrap();
    assert!(source.catalog().definitions().is_empty());

    // Trust is resolved when runtime roots are assembled, not granted by diagnostics.
    builder.shared_mut().config.project_executables = Some(true);
    let trusted = listing(&builder);
    assert_eq!(trusted.catalog().definitions().len(), 1);
    // An actually missing agent in admitted roots retains the generic diagnostic.
    std::fs::remove_file(workspace_path.join(".otto/agents/reviewer/AGENT.md")).unwrap();
    let missing = trusted.catalog();
    let diagnostics = missing.diagnostics().join("\n");
    assert!(missing.definitions().is_empty());
    assert!(
        diagnostics.contains("references unknown agent \"reviewer\""),
        "{diagnostics}"
    );
    assert!(!diagnostics.contains("executable trust"), "{diagnostics}");
    assert!(
        !diagnostics.contains("invalid or unreadable"),
        "{diagnostics}"
    );

    // An admitted but malformed definition is known to discovery, not guessed.
    agent(&workspace_path, "---\nname: [invalid YAML\n---\n");
    let invalid = trusted.catalog().diagnostics().join("\n");
    assert!(
        invalid.contains("agent definition is invalid or unreadable"),
        "{invalid}"
    );
}

#[test]
fn disabled_conversational_agents_are_reported_without_disabling_workflow_discovery() {
    let workspace = tempfile::tempdir().unwrap();
    let mut builder = fixtures::builder(workspace.path(), workspace.path());
    builder.shared_mut().config.agents.enabled = Some(false);
    let mut tools = Vec::new();
    let wiring = builder
        .build_catalogs(&mut tools, 65536, &mut Vec::new())
        .unwrap();
    assert_eq!(
        wiring
            .agent_catalog
            .unavailable_reason("reviewer")
            .as_deref(),
        Some("agents are disabled by configuration")
    );
    // Internal workflow agents remain enabled by the established runtime contract.
    agent(workspace.path(), VALID);
    let (_, roots, context) = super::workflow::agent_roots(&builder).unwrap();
    let (catalog, _) = crate::subagent::Catalog::discover(&roots);
    assert!(
        catalog
            .with_discovery_context(context)
            .lookup("reviewer")
            .is_some()
    );
}
