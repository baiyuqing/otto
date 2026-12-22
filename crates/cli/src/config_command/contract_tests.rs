use super::*;

#[test]
fn explain_rejects_extra_arguments_and_set_rejects_json_without_writing() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let env = HashMap::from([("HOME".into(), home.path().display().to_string())]);
    let cwd = workspace.path().to_str().unwrap();
    for args in [
        &["explain", "unexpected", "--scope", "user"][..],
        &["explain", "unexpected"],
        &["explain", "--scope", "user"],
        &["set", "ui.mode", "'repl'", "--scope", "local", "--json"],
        &["set", "ui.mode", "--scope", "local"],
    ] {
        let args: Vec<_> = args
            .iter()
            .copied()
            .chain(["--cwd", cwd])
            .map(str::to_owned)
            .collect();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        assert_eq!(run(&args, &mut stdout, &mut stderr, &env), 1, "{args:?}");
        assert!(stdout.is_empty());
        assert!(
            String::from_utf8(stderr)
                .unwrap()
                .contains("usage: otto config")
        );
        assert!(!workspace.path().join(".otto/config.local.toml").exists());
    }
}

#[test]
fn user_scope_set_updates_the_selected_configuration_not_the_default() {
    let home = tempfile::tempdir().unwrap();
    let env = HashMap::from([("HOME".into(), home.path().display().to_string())]);
    let target = home.path().join("custom.toml");
    std::fs::write(&target, "[ui]\nmode = 'auto'\n").unwrap();
    let args = [
        "set",
        "ui.mode",
        "'repl'",
        "--scope",
        "user",
        "--config",
        target.to_str().unwrap(),
        "--cwd",
        home.path().to_str().unwrap(),
    ]
    .map(str::to_owned);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert_eq!(
        run(&args, &mut stdout, &mut stderr, &env),
        0,
        "{}",
        String::from_utf8_lossy(&stderr)
    );
    let saved = std::fs::read_to_string(target).unwrap();
    assert_eq!(otto_config::parse(&saved).unwrap().ui.mode, "repl");
    assert!(!home.path().join(".config/otto/config.toml").exists());
}

/// Runs `otto config set` in `workspace` with `home` as `HOME`.
fn set(
    home: &std::path::Path,
    workspace: &std::path::Path,
    args: &[&str],
) -> (i32, String, String) {
    let args: Vec<_> = ["set"]
        .iter()
        .chain(args)
        .copied()
        .chain(["--cwd", workspace.to_str().unwrap()])
        .map(str::to_owned)
        .collect();
    let env = HashMap::from([("HOME".into(), home.display().to_string())]);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run(&args, &mut stdout, &mut stderr, &env);
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

#[test]
fn user_scope_set_creates_a_missing_file_and_accepts_user_only_fields() {
    let home = tempfile::tempdir().unwrap();
    // The project rule compares against the canonical workspace path.
    let home_path = home.path().canonicalize().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let target = home_path.join(".config/otto/config.toml");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    // `sandbox.driver` is refused in project files and allowed in the user file.
    // The rule follows the scope, so it holds with the user file inside the workspace.
    let (code, stdout, stderr) = set(
        &home_path,
        &home_path,
        &["sandbox.driver", "'off'", "--scope", "user"],
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains(".otto/config.local.toml"), "{stdout}");
    assert!(!stdout.contains("may shadow this value"), "{stdout}");
    let saved = otto_config::parse(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(saved.sandbox.driver.as_deref(), Some("off"));

    let (code, _, stderr) = set(
        &home_path,
        workspace.path(),
        &["sandbox.driver", "'off'", "--scope", "local"],
    );
    assert_eq!(code, 1);
    assert!(
        stderr.contains("not permitted in project configuration"),
        "{stderr}"
    );
}

#[test]
fn local_scope_set_prints_the_ignore_hint_and_user_scope_set_reports_shadowing() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".config/otto")).unwrap();
    std::fs::create_dir(workspace.path().join(".otto")).unwrap();
    for _ in 0..2 {
        // The second run finds its own file as the origin of the value.
        let (code, stdout, stderr) = set(
            home.path(),
            workspace.path(),
            &["ui.mode", "'repl'", "--scope", "local"],
        );
        assert_eq!(code, 0, "{stderr}");
        assert!(
            stdout.contains("Add .otto/config.local.toml to repository ignore rules."),
            "{stdout}"
        );
        assert!(!stdout.contains("may shadow this value"), "{stdout}");
    }

    let (code, stdout, stderr) = set(
        home.path(),
        workspace.path(),
        &["ui.mode", "'auto'", "--scope", "user"],
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("may shadow this value"), "{stdout}");
}

#[test]
fn set_rejects_an_unknown_flag_in_place_of_the_key() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let (code, stdout, stderr) = set(
        home.path(),
        workspace.path(),
        &["--unknown", "1", "--scope", "user"],
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(stderr.contains("usage: otto config"), "{stderr}");
}
