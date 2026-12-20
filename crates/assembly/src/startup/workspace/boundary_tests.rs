//! The redaction completeness `configure_with_readers` folds into the startup
//! boundary, and `canonical_workspace`.

use super::*;
use otto_config::ProviderEntry;
use otto_redact::redactor::REDACTION_MARKER;

/// A model-less configuration, which the endpoint preflight accepts, with one
/// provider whose key variable name carries no sensitive suffix.
fn loaded(complete: bool) -> Loaded {
    let mut config = File::default();
    config.providers.insert(
        "gateway".into(),
        ProviderEntry {
            type_: "openai-compatible".into(),
            base_url: "https://gw.example.com/v1".into(),
            trusted_origins: vec!["https://gw.example.com".into()],
            api_key_env: "GATEWAY_AUTH_VALUE".into(),
            ..Default::default()
        },
    );
    Loaded {
        boundary: StartupBoundary {
            sandbox_secrets: vec!["fixture-process-value".into()],
            complete,
            config: File::default(),
            environment: HashMap::new(),
            base_url: String::new(),
        },
        home: "/fixture-home".into(),
        config_path: String::new(),
        config,
    }
}

fn configure(loaded: &mut Loaded, host_entries: &[Vec<u8>], auth_complete: bool) {
    let mut stderr = Vec::new();
    configure_with_readers(
        loaded,
        host_entries,
        &HashMap::new(),
        &Overrides::default(),
        &mut stderr,
        config_environment,
        |_| CapturedAuth {
            complete: auth_complete,
            redaction_values: vec!["fixture-auth-value".into()],
            ..Default::default()
        },
    )
    .expect("configure");
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
}

fn gateway_entry() -> Vec<u8> {
    b"GATEWAY_AUTH_VALUE=fixture-gateway-value".to_vec()
}

#[test]
fn configure_merges_the_process_provider_and_auth_redactions() {
    let mut loaded = loaded(true);
    configure(&mut loaded, &[gateway_entry()], true);

    assert!(loaded.boundary.complete);
    assert_eq!(
        loaded.boundary.sandbox_secrets,
        [
            "fixture-gateway-value",
            "fixture-process-value",
            "fixture-auth-value",
        ]
    );
    assert_eq!(loaded.boundary.environment["HOME"], "/fixture-home");
    assert_eq!(loaded.boundary.config, loaded.config);
    assert!(loaded.boundary.allows_dynamic());
    assert_eq!(
        loaded.boundary.redact("fixture-gateway-value"),
        REDACTION_MARKER
    );
}

/// Completeness only narrows: a boundary that was incomplete before
/// `configure` stays incomplete although the configured snapshot and the
/// captured credentials are complete.
#[test]
fn configure_keeps_an_incomplete_startup_boundary_incomplete() {
    let mut loaded = loaded(false);
    configure(&mut loaded, &[gateway_entry()], true);

    assert!(!loaded.boundary.complete);
    assert!(!loaded.boundary.allows_dynamic());
    assert_eq!(loaded.boundary.redact("fixture-gateway-value"), "");
}

#[test]
fn configure_closes_the_boundary_on_incomplete_credentials() {
    let mut loaded = loaded(true);
    configure(&mut loaded, &[gateway_entry()], false);
    assert!(!loaded.boundary.complete);
    assert!(
        loaded
            .boundary
            .sandbox_secrets
            .contains(&"fixture-auth-value".to_string())
    );
}

#[test]
fn configure_closes_the_boundary_on_a_rejected_configured_snapshot() {
    let mut loaded = loaded(true);
    configure(
        &mut loaded,
        &[gateway_entry(), b"1INVALID=x".to_vec()],
        true,
    );
    assert!(!loaded.boundary.complete);
    assert!(
        loaded
            .boundary
            .sandbox_secrets
            .contains(&"fixture-gateway-value".to_string())
    );
}

// ---- canonical_workspace ----

fn open_boundary() -> StartupBoundary {
    StartupBoundary {
        sandbox_secrets: Vec::new(),
        complete: true,
        config: File::default(),
        environment: HashMap::new(),
        base_url: String::new(),
    }
}

#[test]
fn canonical_workspace_resolves_symbolic_links() {
    let root = tempfile::tempdir().expect("root");
    let target = root.path().join("target");
    std::fs::create_dir(&target).expect("target");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    let expected = std::fs::canonicalize(&target).expect("canonical target");

    assert_eq!(
        canonical_workspace(link.to_str().expect("UTF-8"), &open_boundary()),
        Ok(expected.to_string_lossy().into_owned())
    );
}

#[test]
fn canonical_workspace_reports_a_file_redacted() {
    let root = tempfile::tempdir().expect("root");
    let file = root.path().join("fixture-secret-file");
    std::fs::write(&file, "").expect("file");
    let canonical = std::fs::canonicalize(&file).expect("canonical file");
    let path = file.to_str().expect("UTF-8");

    assert_eq!(
        canonical_workspace(path, &open_boundary()),
        Err(format!(
            "resolve cwd: not a directory: {}",
            canonical.display()
        ))
    );

    let mut redacting = open_boundary();
    redacting.sandbox_secrets = vec!["fixture-secret-file".into()];
    let redacted = canonical_workspace(path, &redacting).expect_err("not a directory");
    assert_eq!(
        redacted,
        format!(
            "resolve cwd: not a directory: {}/{REDACTION_MARKER}",
            canonical.parent().expect("parent").display()
        )
    );

    let mut closed = open_boundary();
    closed.complete = false;
    assert_eq!(canonical_workspace(path, &closed), Err(String::new()));
}
