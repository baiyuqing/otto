use super::*;

#[test]
fn plugin_list_is_empty_and_inspect_reports_a_missing_package() {
    let home = tempfile::tempdir().unwrap();
    let env = HashMap::from([("HOME".into(), home.path().display().to_string())]);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert_eq!(run(&["list".into()], &mut stdout, &mut stderr, &env), 0);
    assert!(stdout.is_empty());
    assert!(stderr.is_empty());
    assert_eq!(
        run(
            &["inspect".into(), "missing".into()],
            &mut stdout,
            &mut stderr,
            &env
        ),
        1
    );
    assert!(stdout.is_empty());
    assert_eq!(stderr, b"otto: plugin is not installed\n");
}

#[test]
fn plugin_install_distinguishes_local_sources_and_revision_options() {
    let home = tempfile::tempdir().unwrap();
    let env = HashMap::from([("HOME".into(), home.path().display().to_string())]);
    let missing = home.path().join("missing-plugin");
    let source = missing.to_str().unwrap();
    for (arguments, diagnostic) in [
        (
            &["install", source][..],
            "local plugin directory is unavailable",
        ),
        (
            &["install", source, "--rev", "short"][..],
            "Git revision must be a full hexadecimal commit ID",
        ),
        (
            &["install", source, "--unknown", "short"][..],
            "usage: otto plugin",
        ),
    ] {
        let arguments: Vec<_> = arguments.iter().map(|arg| (*arg).to_owned()).collect();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        assert_eq!(run(&arguments, &mut stdout, &mut stderr, &env), 1);
        assert!(stdout.is_empty());
        let stderr = String::from_utf8(stderr).unwrap();
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}

#[test]
fn plugin_trust_and_state_changes_are_reported_and_stored() {
    let fixture = otto_plugin::plugin_package::Fixture::new();
    let package = fixture.package("example");
    fixture.install(&package);
    for (action, diagnostic) in [
        ("trust", "Trusted. Start a new session"),
        ("revoke", "Plugin example: revoke."),
        ("disable", "Plugin example: disable."),
        ("enable", "Plugin example: enable."),
        ("remove", "Plugin example: remove."),
    ] {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let code = run(
            &[action.into(), "example".into()],
            &mut stdout,
            &mut stderr,
            &fixture.env(),
        );
        assert_eq!(code, 0, "{action}: {}", String::from_utf8_lossy(&stderr));
        let stdout = String::from_utf8(stdout).unwrap();
        assert!(stdout.contains(diagnostic), "{action}: {stdout}");
        let trusted = fixture.service().list().unwrap().iter().any(|p| p.trusted);
        assert_eq!(trusted, action == "trust", "{action}");
    }
    assert!(fixture.service().list().unwrap().is_empty());
}
