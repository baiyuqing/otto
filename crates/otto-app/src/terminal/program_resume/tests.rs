use super::*;

const TOKEN: &str = "dummy-token-replace-me";

fn launch(repl_flag: bool) -> Launch {
    Launch {
        program: Program::Absolute(PathBuf::from("/opt/otto/bin/otto")),
        directory: PathBuf::from("/Users/user/project"),
        repl_flag,
    }
}

/// Decodes the `argv` and `cwd` fields of the last report in `output`.
fn decoded(output: &[u8]) -> (Vec<String>, Option<String>) {
    use base64::Engine as _;
    let text = std::str::from_utf8(output).expect("ASCII");
    let body = text
        .rsplit("\x1b]7577;")
        .next()
        .and_then(|rest| rest.strip_suffix("\x1b\\"))
        .expect("one report");
    let field = |name: &str| {
        body.split(':')
            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    };
    let decode = |value: &str| {
        String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(value)
                .expect("base64"),
        )
        .expect("utf-8")
    };
    let argv = field("argv")
        .expect("argv")
        .split(',')
        .map(decode)
        .collect();
    (argv, field("cwd").map(|value| decode(&value)))
}

fn enabled(repl_flag: bool) -> ProgramResume {
    ProgramResume::new(Token::parse(TOKEN), launch(repl_flag))
}

#[test]
fn reports_the_executable_the_session_file_and_the_directory() {
    let mut resume = enabled(false);
    let mut output = Vec::new();
    resume.observe(&mut output, "/home/user/.otto/sessions/a.jsonl");
    let (argv, cwd) = decoded(&output);
    assert_eq!(
        argv,
        [
            "/opt/otto/bin/otto",
            "--resume",
            "/home/user/.otto/sessions/a.jsonl"
        ]
    );
    assert_eq!(cwd.as_deref(), Some("/Users/user/project"));
}

#[test]
fn a_repl_selected_by_flag_is_repeated() {
    let mut resume = enabled(true);
    let mut output = Vec::new();
    resume.observe(&mut output, "/s/a.jsonl");
    let (argv, _) = decoded(&output);
    assert_eq!(argv[3..], ["--ui", "repl"]);
}

#[test]
fn an_unusable_executable_path_falls_back_to_the_bare_name() {
    for program in [
        Program::Absolute(PathBuf::from("relative/otto")),
        Program::Absolute(PathBuf::from("/a\nb")),
        Program::Unknown,
        Program::OnPath,
    ] {
        let mut resume = ProgramResume::new(
            Token::parse(TOKEN),
            Launch {
                program,
                ..launch(false)
            },
        );
        let mut output = Vec::new();
        resume.observe(&mut output, "/s/a.jsonl");
        assert_eq!(decoded(&output).0[0], "otto");
    }
}

fn executable(directory: &Path, name: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = directory.join(name);
    std::fs::write(&path, "#!/bin/sh\n").expect("write executable");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

fn path_of(directories: &[&Path]) -> std::ffi::OsString {
    std::env::join_paths(directories).expect("join PATH")
}

#[test]
fn the_first_otto_on_path_that_is_running_gives_the_bare_name() {
    let bin = tempfile::tempdir().expect("bin");
    let running = executable(bin.path(), "otto");
    let path = path_of(&[bin.path()]);
    assert_eq!(
        Program::resolve(Some(&path), Some(&running)),
        Program::OnPath
    );
}

#[test]
fn an_earlier_different_otto_on_path_gives_the_absolute_path() {
    let first = tempfile::tempdir().expect("first");
    let second = tempfile::tempdir().expect("second");
    executable(first.path(), "otto");
    let running = executable(second.path(), "otto");
    let path = path_of(&[first.path(), second.path()]);
    assert_eq!(
        Program::resolve(Some(&path), Some(&running)),
        Program::Absolute(running)
    );
}

#[test]
fn an_executable_that_is_not_on_path_gives_the_absolute_path() {
    let bin = tempfile::tempdir().expect("bin");
    let elsewhere = tempfile::tempdir().expect("elsewhere");
    let running = executable(elsewhere.path(), "otto");
    for path in [Some(path_of(&[bin.path()])), None] {
        assert_eq!(
            Program::resolve(path.as_deref(), Some(&running)),
            Program::Absolute(running.clone())
        );
    }
}

#[test]
fn empty_relative_and_missing_path_entries_are_skipped() {
    let bin = tempfile::tempdir().expect("bin");
    let running = executable(bin.path(), "otto");
    let missing = bin.path().join("missing");
    let path = format!(
        ":relative/dir:{}:{}",
        missing.display(),
        bin.path().display()
    );
    assert_eq!(
        Program::resolve(Some(std::ffi::OsStr::new(&path)), Some(&running)),
        Program::OnPath
    );
}

#[test]
fn a_file_that_is_not_executable_or_is_a_directory_is_not_otto() {
    use std::os::unix::fs::PermissionsExt as _;
    let plain = tempfile::tempdir().expect("plain");
    let bin = tempfile::tempdir().expect("bin");
    let not_executable = plain.path().join("otto");
    std::fs::write(&not_executable, "").expect("write");
    std::fs::set_permissions(&not_executable, std::fs::Permissions::from_mode(0o644))
        .expect("chmod");
    let directory = tempfile::tempdir().expect("directory");
    std::fs::create_dir(directory.path().join("otto")).expect("directory named otto");
    let running = executable(bin.path(), "otto");
    let path = path_of(&[plain.path(), directory.path(), bin.path()]);
    assert_eq!(
        Program::resolve(Some(&path), Some(&running)),
        Program::OnPath
    );
}

#[test]
fn a_symlink_on_path_to_the_running_executable_gives_the_bare_name() {
    let target = tempfile::tempdir().expect("target");
    let links = tempfile::tempdir().expect("links");
    let running = executable(target.path(), "otto-real");
    std::os::unix::fs::symlink(&running, links.path().join("otto")).expect("symlink");
    let path = path_of(&[links.path()]);
    assert_eq!(
        Program::resolve(Some(&path), Some(&running)),
        Program::OnPath
    );
}

#[test]
fn an_unknown_executable_gives_the_unknown_program() {
    let path = path_of(&[Path::new("/usr/bin")]);
    assert_eq!(Program::resolve(Some(&path), None), Program::Unknown);
}

#[test]
fn no_session_file_writes_nothing_and_a_lost_one_clears() {
    let mut resume = enabled(false);
    let mut output = Vec::new();
    resume.observe(&mut output, "");
    assert!(output.is_empty());
    resume.observe(&mut output, "/s/a.jsonl");
    let reported = output.len();
    resume.observe(&mut output, "/s/a.jsonl");
    assert_eq!(
        output.len(),
        reported,
        "an unchanged file is not written twice"
    );
    resume.observe(&mut output, "");
    assert!(String::from_utf8_lossy(&output[reported..]).contains("clear=1"));
}

#[test]
fn observe_again_writes_an_unchanged_command() {
    let mut resume = enabled(false);
    let mut output = Vec::new();
    resume.observe(&mut output, "/s/a.jsonl");
    let reported = output.len();
    resume.observe_again(&mut output, "/s/a.jsonl");
    assert!(output.len() > reported);
}

#[test]
fn a_session_path_with_a_control_character_clears_the_old_command() {
    let mut resume = enabled(false);
    let mut output = Vec::new();
    resume.observe(&mut output, "/s/a.jsonl");
    let reported = output.len();
    resume.observe(&mut output, "/s/b\n.jsonl");
    assert!(String::from_utf8_lossy(&output[reported..]).contains("clear=1"));
}

#[test]
fn the_default_is_disabled() {
    let mut resume = ProgramResume::default();
    let mut output = Vec::new();
    resume.observe(&mut output, "/s/a.jsonl");
    resume.end(&mut output);
    assert!(output.is_empty());
    assert!(!resume.is_active());
}
