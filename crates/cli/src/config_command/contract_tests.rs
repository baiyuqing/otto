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
