//! Clipboard helper selection. These tests never start a real clipboard
//! helper: `copy_with` runs `/bin/sh`, and `copy` runs in a re-executed test
//! binary whose `PATH` holds only synthetic helper scripts.
use super::*;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

const SCENARIO: &str = "OTTO_TUI_CLIPBOARD_TEST_SCENARIO";
const OUTPUT: &str = "OTTO_TUI_CLIPBOARD_TEST_OUTPUT";

#[test]
fn a_helper_receives_the_text_on_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("copied.txt");
    let output_arg = output.to_str().unwrap();
    copy_with(
        "/bin/sh",
        &["-c", "/bin/cat > \"$0\"", output_arg],
        "copied 文字\n",
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "copied 文字\n");
}

#[test]
fn a_helper_that_exits_with_failure_is_an_error() {
    let error = copy_with("/bin/sh", &["-c", "/bin/cat >/dev/null; exit 3"], "text").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(error.to_string(), "/bin/sh failed");
}

fn name_of<F: Fn()>(_: &F) -> String {
    let path = std::any::type_name::<F>();
    let path = path.strip_suffix("::{{closure}}").unwrap_or(path);
    path.split_once("::")
        .map_or(path, |(_, test)| test)
        .to_owned()
}

fn helper_names() -> Vec<&'static str> {
    CLIPBOARD_HELPERS.iter().map(|(name, _)| *name).collect()
}

/// Runs in the re-executed test binary.
fn run_scenario(scenario: &str) {
    match scenario {
        "missing" => {
            let error = copy("text").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert_eq!(
                error.to_string(),
                format!(
                    "no clipboard helper found (tried {})",
                    helper_names().join(", ")
                )
            );
        }
        "failing" => {
            let error = copy("text").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Other);
            assert_eq!(error.to_string(), format!("{} failed", helper_names()[0]));
        }
        "recording" => copy("copied text").unwrap(),
        other => panic!("unknown scenario {other}"),
    }
}

/// Runs `copy` in a child test process whose `PATH` is `path`.
fn run_child(name: &str, scenario: &str, path: &Path, output: &Path) {
    let child = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(SCENARIO, scenario)
        .env(OUTPUT, output)
        .env("PATH", path)
        .stdin(Stdio::null())
        .output()
        .expect("run the clipboard scenario process");
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success(),
        "clipboard scenario {scenario} failed: {stdout}{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        stdout.contains("1 passed; 0 failed;"),
        "child did not run the {scenario} scenario: {stdout}"
    );
}

fn install_helper(dir: &Path, script: &str) {
    let helper = dir.join(CLIPBOARD_HELPERS[0].0);
    std::fs::write(&helper, script).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn copy_tries_the_next_helper_only_when_one_is_not_installed() {
    if let Some(scenario) = std::env::var_os(SCENARIO) {
        run_scenario(scenario.to_str().unwrap());
        return;
    }
    let name = name_of(&|| {});
    let output_dir = tempfile::tempdir().unwrap();
    let output = output_dir.path().join("clipboard.txt");

    let empty = tempfile::tempdir().unwrap();
    run_child(&name, "missing", empty.path(), &output);

    let failing = tempfile::tempdir().unwrap();
    install_helper(failing.path(), "#!/bin/sh\n/bin/cat >/dev/null\nexit 1\n");
    run_child(&name, "failing", failing.path(), &output);

    let recording = tempfile::tempdir().unwrap();
    install_helper(
        recording.path(),
        &format!("#!/bin/sh\n/bin/cat > \"${OUTPUT}\"\n"),
    );
    run_child(&name, "recording", recording.path(), &output);
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "copied text");
}
