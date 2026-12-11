//! Narrowed write scopes under real `sandbox-exec`.

use super::*;
use crate::sandbox::{Driver as _, Request, Streams, WritePattern, WriteScope};

/// Runs `script` under `scope` with the private `TMPDIR` and returns whether
/// it exited 0 and its stdout.
async fn run_scoped(fixture: &Reconfigure, scope: &WriteScope, script: &str) -> (bool, String) {
    let directories = fixture.driver.private_directories();
    let mut stdout = Vec::new();
    let (status, result) = fixture
        .driver
        .execute(
            Request {
                argv: vec!["/bin/sh".to_string(), "-c".to_string(), script.to_string()],
                dir: fixture.workspace.clone(),
                env: vec![
                    "PATH=/usr/bin:/bin".to_string(),
                    format!("TMPDIR={}", directories.temp.display()),
                ],
                write_scope: scope.clone(),
                ..Default::default()
            },
            Streams {
                stdout: &mut stdout,
                stderr: &mut Vec::new(),
            },
            &CancellationToken::new(),
        )
        .await;
    assert!(result.is_ok(), "{scope:?}: {result:?}");
    (
        status.code == 0 && !status.signaled,
        String::from_utf8_lossy(&stdout).into_owned(),
    )
}

fn owned(patterns: &[&str]) -> WriteScope {
    WriteScope::Paths(
        patterns
            .iter()
            .map(|pattern| WritePattern::parse(pattern).expect("pattern"))
            .collect(),
    )
}

#[tokio::test]
async fn private_only_denies_every_workspace_write_and_keeps_the_temporary_directory() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    std::fs::create_dir(fixture.workspace.join("docs")).expect("docs");
    std::fs::write(fixture.workspace.join("docs/existing.md"), "before").expect("seed");
    for script in [
        "printf x > created.txt",
        "printf x > docs/existing.md",
        "mkdir new-directory",
        "rm docs/existing.md",
        "mv docs/existing.md docs/moved.md",
    ] {
        let (ok, _) = run_scoped(&fixture, &WriteScope::PrivateOnly, script).await;
        assert!(!ok, "private_only allowed: {script}");
    }
    assert!(!fixture.workspace.join("created.txt").exists());
    assert!(!fixture.workspace.join("new-directory").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.workspace.join("docs/existing.md")).expect("kept"),
        "before"
    );
    let (ok, output) = run_scoped(
        &fixture,
        &WriteScope::PrivateOnly,
        r#"printf private > "$TMPDIR/probe" && cat "$TMPDIR/probe""#,
    )
    .await;
    assert!(ok && output == "private", "{output:?}");

    let (ok, _) = run_scoped(&fixture, &WriteScope::Workspace, "printf x > created.txt").await;
    assert!(ok, "the base profile no longer writes the workspace");
}

#[tokio::test]
async fn owned_paths_write_only_inside_their_patterns() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    for directory in ["docs/sub", "crates/otto", "outside"] {
        std::fs::create_dir_all(fixture.workspace.join(directory)).expect("directory");
    }
    std::fs::write(fixture.workspace.join("crates/otto/lib.rs"), "crate").expect("seed");
    let scope = owned(&["docs/**", "notes/*.md"]);
    for script in [
        "printf x > docs/a.md",
        "printf x > docs/sub/deep.txt",
        "mkdir -p docs/new/dir && printf x > docs/new/dir/file",
        "mkdir notes",
    ] {
        let (ok, _) = run_scoped(&fixture, &scope, script).await;
        if script == "mkdir notes" {
            assert!(!ok, "a directory outside every pattern was created");
        } else {
            assert!(ok, "owned_paths refused: {script}");
        }
    }
    for script in [
        "printf x > crates/otto/lib.rs",
        "printf x > top.txt",
        "ln -s ../crates docs/link && printf x > docs/link/otto/lib.rs",
        "ln crates/otto/lib.rs docs/hard-link",
        "printf x > docs/../outside/escape",
    ] {
        let (ok, _) = run_scoped(&fixture, &scope, script).await;
        assert!(!ok, "owned_paths allowed: {script}");
    }
    assert_eq!(
        std::fs::read_to_string(fixture.workspace.join("crates/otto/lib.rs")).expect("kept"),
        "crate"
    );
    assert!(!fixture.workspace.join("outside/escape").exists());
    assert!(!fixture.workspace.join("top.txt").exists());
}

#[tokio::test]
async fn scoped_profiles_are_cached_and_regenerated_after_reconfigure() {
    let Some(fixture) = reconfigure_fixture().await else {
        return;
    };
    let scope = owned(&["docs/**"]);
    std::fs::create_dir(fixture.workspace.join("docs")).expect("docs");
    for _ in 0..2 {
        let (ok, _) = run_scoped(&fixture, &scope, "printf x > docs/a.md").await;
        assert!(ok);
    }
    let (ok, _) = run_scoped(&fixture, &WriteScope::PrivateOnly, "true").await;
    assert!(ok);
    let first = fixture.driver.scoped_profile_paths().await;
    assert_eq!(first.len(), 2, "one profile per distinct scope: {first:?}");
    for path in &first {
        let text = std::fs::read_to_string(path).expect("scoped profile");
        assert!(text.contains("OTTO-DYNAMIC-WRITE-BEGIN"), "{path}");
    }

    fixture
        .driver
        .reconfigure(
            Vec::new(),
            Vec::new(),
            vec![fixture.workspace.to_str().expect("workspace").to_string()],
            NetworkMode::Allow,
            &CancellationToken::new(),
        )
        .await
        .expect("reconfigure");
    assert!(fixture.driver.scoped_profile_paths().await.is_empty());
    for path in &first {
        assert!(!std::path::Path::new(path).exists(), "{path} was kept");
    }
    let (ok, _) = run_scoped(&fixture, &scope, "printf y > docs/a.md").await;
    assert!(ok);
    let (ok, _) = run_scoped(&fixture, &scope, "printf y > outside.txt").await;
    assert!(!ok, "the regenerated profile allowed a write outside docs");
    let regenerated = fixture.driver.scoped_profile_paths().await;
    assert_eq!(regenerated.len(), 1);
    assert!(
        !first.contains(&regenerated[0]),
        "a stale profile was reused"
    );
    let text = std::fs::read_to_string(&regenerated[0]).expect("regenerated profile");
    assert!(
        text.contains("com.apple.trustd"),
        "the regenerated profile does not carry the new network mode"
    );
}
