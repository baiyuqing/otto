use super::*;
use std::io::Cursor;

#[tokio::test]
async fn early_dispatch_sends_each_command_to_its_own_handler() {
    for (command, status, expected_stdout, expected_stderr) in [
        ("config", 0, "usage: otto config", ""),
        ("workflow", 0, "usage: otto workflow", ""),
        ("plugin", 1, "", "usage: otto plugin"),
    ] {
        let home = tempfile::tempdir().expect("temporary home");
        let environment = [format!("HOME={}", home.path().display()).into_bytes()];
        let mut stdin: Box<dyn BufRead + Send> = Box::new(Cursor::new(Vec::<u8>::new()));
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let exit = run_subcommand(
            &[command.to_owned()],
            &mut stdin,
            &mut stdout,
            &mut stderr,
            &environment,
            &CancellationToken::new(),
        )
        .await;
        assert_eq!(exit, Some(status), "{command}");
        for (output, expected) in [(stdout, expected_stdout), (stderr, expected_stderr)] {
            let output = String::from_utf8(output).expect("CLI writes UTF-8");
            if expected.is_empty() {
                assert!(output.is_empty(), "{command}: {output}");
            } else {
                assert!(output.contains(expected), "{command}: {output}");
            }
        }
    }
}
