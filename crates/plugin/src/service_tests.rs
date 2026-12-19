//! Tests of the registry file, the Git source checks and the snapshot limits,
//! modes and digest of `Service` and the private helpers of `lib.rs`.
use super::*;
use crate::plugin_package::Fixture;
use std::sync::{Mutex, mpsc};

const REVISION_ERROR: &str = "Git revision must be a full hexadecimal commit ID";
const SOURCE_ERROR: &str = "unsupported Git source";
const URL_ERROR: &str = "Git URL must not contain credentials or query parameters";
const GIT_ERROR: &str = "Git operation failed (check source, commit and authentication)";
/// A full SHA-1 commit ID: 40 lowercase hexadecimal digits.
const SHA1_REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

/// The tests that read 256 MiB files run one at a time to bound memory use.
static LARGE_FILES: Mutex<()> = Mutex::new(());

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}
fn registry_path(f: &Fixture) -> PathBuf {
    f.home.path().join(".otto/plugins/registry.json")
}
fn mutate_registry(f: &Fixture, edit: impl FnOnce(&mut serde_json::Value)) {
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(registry_path(f)).unwrap()).unwrap();
    edit(&mut value);
    fs::write(registry_path(f), serde_json::to_vec(&value).unwrap()).unwrap();
}
fn install_git(source: &str, revision: &str) -> String {
    let f = Fixture::new();
    f.service().install(source, Some(revision)).unwrap_err()
}
/// A directory chain `d/d/...` of `levels` directories below `root`.
fn nested(root: &Path, levels: usize) -> PathBuf {
    let mut path = root.to_path_buf();
    for _ in 0..levels {
        path.push("d");
    }
    fs::create_dir_all(&path).unwrap();
    path
}
fn many_files(root: &Path, count: usize) {
    for i in 0..count {
        fs::write(root.join(format!("f{i:05}")), b"").unwrap();
    }
}

#[test]
fn registry_is_empty_before_the_state_directory_exists() {
    let home = tempfile::tempdir().unwrap();
    let service = Service::new(home.path());
    assert!(service.list().unwrap().is_empty());
    assert_eq!(
        service.inspect("example").unwrap_err(),
        "plugin is not installed"
    );
    assert!(!home.path().join(".otto").exists(), "reads create no state");
}

#[test]
fn registry_reports_an_unopenable_state_directory() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join(".otto")).unwrap();
    fs::write(home.path().join(".otto/plugins"), "not a directory").unwrap();
    assert_eq!(
        Service::new(home.path()).list().unwrap_err(),
        "cannot open plugin registry"
    );
}

#[test]
fn registry_is_empty_without_registry_file_and_reports_an_unreadable_one() {
    let f = Fixture::new();
    f.install(&f.package("example"));
    fs::remove_file(registry_path(&f)).unwrap();
    assert!(f.service().list().unwrap().is_empty());
    // One byte over the 1 MiB read limit of `package::read`.
    let file = fs::File::create(registry_path(&f)).unwrap();
    file.set_len((1 << 20) + 1).unwrap();
    assert_eq!(
        f.service().list().unwrap_err(),
        "package JSON exceeds 1 MiB"
    );
}

#[test]
fn registry_identity_requires_a_lowercase_sha256_digest() {
    let f = Fixture::new();
    let p = f.install(&f.package("example"));
    let original = fs::read(registry_path(&f)).unwrap();
    for digest in [
        p.digest.to_ascii_uppercase(),
        p.digest[..63].to_owned(),
        format!("{}g", &p.digest[..63]),
    ] {
        fs::write(registry_path(&f), &original).unwrap();
        mutate_registry(&f, |v| {
            v["packages"]["example"]["digest"] = digest.clone().into();
        });
        assert_eq!(
            f.service().list().unwrap_err(),
            "invalid plugin registry identity",
            "{digest}"
        );
    }
    fs::write(registry_path(&f), &original).unwrap();
    assert_eq!(f.service().inspect("example").unwrap().digest, p.digest);
}

#[test]
fn registry_over_one_mebibyte_is_not_written() {
    let f = Fixture::new();
    f.install(&f.package("example"));
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(registry_path(&f)).unwrap()).unwrap();
    let entry = value["packages"]["example"].clone();
    let mut i = 0;
    // Add entries until the pretty-printed form that `save` writes exceeds
    // 1 MiB while the compact form that the test writes stays readable.
    while serde_json::to_vec_pretty(&value).unwrap().len() <= 1 << 20 {
        let name = format!("pkg-{i:05}");
        let mut copy = entry.clone();
        copy["name"] = name.clone().into();
        copy["package"]["name"] = name.clone().into();
        value["packages"][&name] = copy;
        i += 1;
    }
    let compact = serde_json::to_vec(&value).unwrap();
    assert!(compact.len() <= 1 << 20, "{}", compact.len());
    fs::write(registry_path(&f), &compact).unwrap();
    assert_eq!(
        f.service().change("example", "disable").unwrap_err(),
        "plugin registry exceeds 1 MiB"
    );
    assert_eq!(fs::read(registry_path(&f)).unwrap(), compact);
    assert!(f.service().inspect("example").unwrap().enabled);
}

#[test]
fn git_revision_must_be_a_full_hexadecimal_commit_id() {
    // A source that `validate_git_source` rejects shows whether the revision
    // check passed without running Git.
    for revision in [
        "main",
        "abc123",
        &SHA1_REVISION[..39],
        &"g".repeat(40),
        &"0".repeat(41),
        &"g".repeat(64),
    ] {
        assert_eq!(
            install_git("-source", revision),
            REVISION_ERROR,
            "{revision}"
        );
    }
    for revision in [
        SHA1_REVISION.to_owned(),
        SHA1_REVISION.to_ascii_uppercase(),
        "0".repeat(64),
    ] {
        assert_eq!(
            install_git("-source", &revision),
            SOURCE_ERROR,
            "{revision}"
        );
    }
}

#[test]
fn git_sources_with_option_syntax_line_breaks_or_transport_prefixes_are_rejected() {
    for source in [
        "-source",
        "-",
        "repo\nother",
        "repo\rother",
        "ext::sh -c touch",
        "fixture::repo",
    ] {
        assert_eq!(
            install_git(source, SHA1_REVISION),
            SOURCE_ERROR,
            "{source:?}"
        );
    }
}

#[test]
fn git_urls_with_unsupported_schemes_credentials_query_or_fragment_are_rejected() {
    // Hosts are the loopback port 1 or a name that ssh rejects before
    // resolving it, so a source accepted by mistake fails without network.
    for source in [
        "unknown-scheme://127.0.0.1:1/repo",
        "https://user@127.0.0.1:1/repo",
        "https://user:secret@127.0.0.1:1/repo",
        "ssh://user:secret@-fixture/repo",
        "https://127.0.0.1:1/repo?ref=main",
        "https://127.0.0.1:1/repo#main",
        "file:///fixture/repo?x=1",
    ] {
        assert_eq!(install_git(source, SHA1_REVISION), URL_ERROR, "{source}");
    }
    assert_eq!(
        install_git("https://exa mple.test/repo", SHA1_REVISION),
        "invalid Git URL"
    );
    for source in ["user@example.test:repo", "user:secret@example.test:repo"] {
        assert_eq!(
            install_git(source, SHA1_REVISION),
            "unsupported Git authentication in URL",
            "{source}"
        );
    }
}

#[test]
fn accepted_git_sources_reach_git() {
    // Each source passes `validate_git_source` and then fails inside Git
    // without network access: a missing local path, a missing `file` URL, and
    // an SSH user with a host name that ssh rejects before resolving it.
    let missing = tempfile::tempdir().unwrap();
    let path = missing.path().join("missing-repo");
    let file_url = url::Url::from_file_path(&path).unwrap().to_string();
    for source in [
        path.to_str().unwrap(),
        file_url.as_str(),
        "ssh://user@-fixture/repo",
    ] {
        assert_eq!(install_git(source, SHA1_REVISION), GIT_ERROR, "{source}");
    }
}

#[test]
fn git_operations_are_stopped_after_thirty_seconds() {
    // A source repository whose configuration includes a FIFO: Git blocks in
    // open(2) on the FIFO until a writer appears.
    let f = Fixture::new();
    let source = f.home.path().join("source-repo");
    let fifo = f.home.path().join("config-fifo");
    let init = Command::new("git")
        .args(["init", "-q"])
        .arg(&source)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(init.status.success());
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(source.join(".git/config"))
        .unwrap();
    writeln!(config, "[include]\n\tpath = {}", fifo.display()).unwrap();
    nix::unistd::mkfifo(&fifo, Mode::from_bits_truncate(0o600)).unwrap();
    let release = |fifo: &Path| {
        use std::os::unix::fs::OpenOptionsExt;
        // Opening the FIFO for writing and closing it gives every waiting
        // reader end-of-file, so no Git process stays blocked.
        let _ = fs::OpenOptions::new()
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(fifo);
    };
    let service = f.service();
    let source_text = source.to_str().unwrap().to_owned();
    let (sender, receiver) = mpsc::channel();
    let start = Instant::now();
    std::thread::spawn(move || {
        let _ = sender.send(service.install(&source_text, Some(SHA1_REVISION)));
    });
    let result = receiver.recv_timeout(Duration::from_secs(90));
    let elapsed = start.elapsed();
    release(&fifo);
    let error = result
        .expect("install returns within 90 s")
        .expect_err("blocked Git fails");
    assert_eq!(error, "Git operation timed out");
    assert!(elapsed >= Duration::from_secs(30), "{elapsed:?}");
}

#[test]
fn copy_and_digest_accept_32_nested_directories_and_reject_33() {
    let source = tempfile::tempdir().unwrap();
    fs::write(nested(source.path(), 32).join("leaf"), "x").unwrap();
    let output = tempfile::tempdir().unwrap();
    copy_package(source.path(), output.path()).unwrap();
    assert_eq!(
        fs::read_to_string(nested(output.path(), 32).join("leaf")).unwrap(),
        "x"
    );
    assert_eq!(
        digest(output.path()).unwrap(),
        digest(source.path()).unwrap()
    );
    nested(source.path(), 33);
    let output = tempfile::tempdir().unwrap();
    assert_eq!(
        copy_package(source.path(), output.path()).unwrap_err(),
        "package directory nesting or symlink cycle exceeds limit"
    );
    assert_eq!(
        digest(source.path()).unwrap_err(),
        "snapshot exceeds nesting limit"
    );
}

#[test]
fn copy_and_digest_accept_10000_entries_and_reject_10001() {
    let source = tempfile::tempdir().unwrap();
    many_files(source.path(), 10000);
    // `.git` is skipped by the copy and not counted.
    fs::create_dir(source.path().join(".git")).unwrap();
    fs::write(source.path().join(".git/HEAD"), "ref").unwrap();
    let output = tempfile::tempdir().unwrap();
    copy_package(source.path(), output.path()).unwrap();
    assert_eq!(fs::read_dir(output.path()).unwrap().count(), 10000);
    assert!(!output.path().join(".git").exists());
    digest(output.path()).unwrap();
    fs::write(source.path().join("f10000"), b"").unwrap();
    let rejected = tempfile::tempdir().unwrap();
    assert_eq!(
        copy_package(source.path(), rejected.path()).unwrap_err(),
        "package exceeds file limit"
    );
    fs::write(output.path().join("f10000"), b"").unwrap();
    assert_eq!(
        digest(output.path()).unwrap_err(),
        "snapshot modified or exceeds file limit"
    );
}

#[test]
fn digest_rejects_a_symlink_in_a_snapshot() {
    let snapshot = tempfile::tempdir().unwrap();
    fs::write(snapshot.path().join("file"), "x").unwrap();
    std::os::unix::fs::symlink("file", snapshot.path().join("link")).unwrap();
    assert_eq!(
        digest(snapshot.path()).unwrap_err(),
        "snapshot modified or exceeds file limit"
    );
}

#[test]
fn copy_and_digest_accept_256_mebibytes_and_reject_one_byte_more() {
    let _serial = LARGE_FILES.lock().unwrap_or_else(|e| e.into_inner());
    let source = tempfile::tempdir().unwrap();
    // Sparse files: the size is set without writing the bytes.
    let big = fs::File::create(source.path().join("big")).unwrap();
    big.set_len(MAX_BYTES).unwrap();
    let output = tempfile::tempdir().unwrap();
    copy_package(source.path(), output.path()).unwrap();
    assert_eq!(
        fs::metadata(output.path().join("big")).unwrap().len(),
        MAX_BYTES
    );
    drop(output);
    let full = digest(source.path()).unwrap();
    big.set_len(MAX_BYTES - 1).unwrap();
    assert_ne!(
        digest(source.path()).unwrap(),
        full,
        "the last byte is part of the digest"
    );
    big.set_len(MAX_BYTES + 1).unwrap();
    let output = tempfile::tempdir().unwrap();
    assert_eq!(
        copy_package(source.path(), output.path()).unwrap_err(),
        "package exceeds 256 MiB"
    );
    assert_eq!(
        digest(source.path()).unwrap_err(),
        "snapshot exceeds byte limit"
    );
}

#[test]
fn digest_format_is_stable() {
    // The digest is persisted in registry.json and names the snapshot
    // directory. Per entry in name order: the length of the path relative to
    // the snapshot (`./...`) as little-endian u64, the path bytes, then `d`
    // and the entries of the directory, or `f`, 1 for an executable file or 0
    // otherwise, the content length as little-endian u64 and the content.
    let snapshot = tempfile::tempdir().unwrap();
    fs::create_dir(snapshot.path().join("bin")).unwrap();
    fs::write(snapshot.path().join("bin/run"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(
        snapshot.path().join("bin/run"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(snapshot.path().join("readme"), "text").unwrap();
    fs::set_permissions(
        snapshot.path().join("readme"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let mut expected = Sha256::new();
    let name = |hash: &mut Sha256, path: &[u8]| {
        hash.update((path.len() as u64).to_le_bytes());
        hash.update(path);
    };
    let file = |hash: &mut Sha256, executable: u8, content: &[u8]| {
        hash.update(b"f");
        hash.update([executable]);
        hash.update((content.len() as u64).to_le_bytes());
        hash.update(content);
    };
    name(&mut expected, b"./bin");
    expected.update(b"d");
    name(&mut expected, b"./bin/run");
    file(&mut expected, 1, b"#!/bin/sh\n");
    name(&mut expected, b"./readme");
    file(&mut expected, 0, b"text");
    assert_eq!(
        digest(snapshot.path()).unwrap(),
        hex::encode(expected.finalize())
    );
}

#[test]
fn installed_snapshot_is_read_only_and_thaw_restores_write_access() {
    let f = Fixture::new();
    let path = f.package("example");
    fs::write(path.join("server.sh"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(path.join("server.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let p = f.install(&path);
    let snapshot = f.service().package_path(&p.digest);
    let modes = |expected: [u32; 5]| {
        let actual = [
            mode(&snapshot),
            mode(&snapshot.join("skills")),
            mode(&snapshot.join("skills/review")),
            mode(&snapshot.join("skills/review/SKILL.md")),
            mode(&snapshot.join("server.sh")),
        ];
        assert_eq!(actual, expected);
    };
    modes([0o555, 0o555, 0o555, 0o444, 0o555]);
    assert_eq!(mode(&snapshot.join("plugin.json")), 0o444);
    thaw(&snapshot).unwrap();
    modes([0o755, 0o755, 0o755, 0o644, 0o755]);
    freeze(&snapshot).unwrap();
    modes([0o555, 0o555, 0o555, 0o444, 0o555]);
    let tree = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("missing", tree.path().join("link")).unwrap();
    assert_eq!(
        thaw(tree.path()).unwrap_err(),
        "snapshot contains an unexpected file"
    );
}

#[test]
fn reinstall_reuses_an_unchanged_snapshot_and_rejects_a_modified_one() {
    let f = Fixture::new();
    let path = f.package("example");
    let service = f.service();
    let first = f.install(&path);
    service.change("example", "remove").unwrap();
    let second = f.install(&path);
    assert_eq!(second.digest, first.digest);
    let packages = |f: &Fixture| {
        let mut names: Vec<String> = fs::read_dir(f.home.path().join(".otto/plugins/packages"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    // The unpublished staging copy is made writable and removed.
    assert_eq!(packages(&f), std::slice::from_ref(&first.digest));
    service.change("example", "remove").unwrap();
    let snapshot = service.package_path(&first.digest);
    thaw(&snapshot).unwrap();
    fs::write(snapshot.join("plugin.json"), "changed").unwrap();
    assert_eq!(
        service.install(path.to_str().unwrap(), None).unwrap_err(),
        "existing plugin snapshot was modified"
    );
    assert!(service.list().unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(snapshot.join("plugin.json")).unwrap(),
        "changed",
        "an existing snapshot is never replaced"
    );
}
