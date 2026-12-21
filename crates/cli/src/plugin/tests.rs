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
