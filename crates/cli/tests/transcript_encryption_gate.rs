#![cfg(not(feature = "env-encrypted-transcripts"))]

use std::process::Command;

#[test]
fn setting_transcript_passphrase_cannot_silently_start_a_plaintext_session() {
    let home = tempfile::tempdir().expect("temporary home");
    let fixture = "synthetic transcript test passphrase";
    let output = Command::new(env!("CARGO_BIN_EXE_otto"))
        .env_clear()
        .env("HOME", home.path())
        .env("OTTO_TRANSCRIPT_KEY", fixture)
        .args(["--prompt", "synthetic transcript body"])
        .output()
        .expect("start otto");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostic");
    assert!(stderr.contains("transcript encryption is not available in this build"));
    assert!(stderr.contains("env-encrypted-transcripts"));
    assert!(stderr.contains("env -u OTTO_TRANSCRIPT_KEY otto"));
    assert!(!stderr.contains(fixture));
    assert!(output.stdout.is_empty());
    assert!(
        home.path()
            .read_dir()
            .expect("inspect home")
            .next()
            .is_none()
    );
}
