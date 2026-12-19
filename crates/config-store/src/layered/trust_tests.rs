//! Executable trust tests: trust record ownership checks, which roots the
//! digest binds, and the depth and size limits of the digested sources.
use super::tests::write;
use super::*;
use std::os::unix::fs::PermissionsExt;

const NOT_USER_OWNED: &str =
    "executable trust records must be user-owned and not writable by others";
const UNSAFE_SOURCES: &str = "unsafe or oversized project executable sources";
const MIB: usize = 1024 * 1024;

fn running_as_root() -> bool {
    nix::unistd::Uid::effective().is_root()
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Writes empty trust records under `home` with owner-only permissions.
fn empty_records(home: &Path) -> PathBuf {
    let trust = home.join(".config/otto/trust");
    write(&trust.join("executables.json"), "{\"projects\":{}}");
    for dir in [
        home.join(".config"),
        home.join(".config/otto"),
        trust.clone(),
    ] {
        chmod(&dir, 0o700);
    }
    chmod(&trust.join("executables.json"), 0o600);
    trust
}

fn hooks_dir(project: &Path) -> PathBuf {
    std::fs::canonicalize(project).unwrap().join(".otto/hooks")
}

#[test]
fn trust_records_that_cannot_be_opened_without_following_a_symlink_are_an_error() {
    let home = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    write(&other.path().join("records.json"), "{\"projects\":{}}");
    let trust = home.path().join(".config/otto/trust");
    std::fs::create_dir_all(&trust).unwrap();
    std::os::unix::fs::symlink(
        other.path().join("records.json"),
        trust.join("executables.json"),
    )
    .unwrap();
    assert_eq!(
        authorized_digest(
            home.path(),
            &home.path().join("config.toml"),
            project.path()
        ),
        Err("cannot read executable trust records".to_string())
    );
}

#[test]
fn trust_records_in_a_group_writable_directory_are_refused() {
    if running_as_root() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let user = home.path().join("config.toml");
    let trust = empty_records(home.path());
    // Owner-only permissions are accepted: no grant exists, so no digest.
    assert_eq!(
        authorized_digest(home.path(), &user, project.path()),
        Ok(None)
    );
    chmod(&trust, 0o770);
    assert_eq!(
        authorized_digest(home.path(), &user, project.path()),
        Err(NOT_USER_OWNED.to_string())
    );
}

#[cfg(target_os = "macos")]
#[test]
fn trust_records_reached_through_a_symlinked_directory_are_refused() {
    // On macOS a symlink created with the default umask has mode 0755, so
    // only the symlink check refuses this path.
    let home = tempfile::tempdir().unwrap();
    let real = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    empty_records(real.path());
    std::os::unix::fs::symlink(real.path().join(".config"), home.path().join(".config")).unwrap();
    assert_eq!(
        authorized_digest(
            home.path(),
            &home.path().join("config.toml"),
            project.path()
        ),
        Err(NOT_USER_OWNED.to_string())
    );
}

#[test]
fn disabled_skill_and_agent_catalogs_are_not_bound_to_the_grant() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let user = home.path().join("config.toml");
    write(
        &user,
        "[skills]\nenabled = false\n[agents]\nenabled = false\n",
    );
    write(&project.path().join(".otto/hooks/h.sh"), "echo hook");
    write(&project.path().join(".otto/skills/a/SKILL.md"), "skill");
    write(&project.path().join(".otto/agents/b/AGENT.md"), "agent");
    assert_eq!(
        set_trust_for(home.path(), &user, project.path(), true),
        Ok(vec![
            hooks_dir(project.path()).join("h.sh").display().to_string()
        ])
    );
}

#[test]
fn custom_catalogs_outside_the_project_are_not_digested() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let user = home.path().join("config.toml");
    let skills = outside.path().join("skills");
    write(&skills.join("a/SKILL.md"), "outside skill");
    write(
        &user,
        &format!("[skills]\npaths = ['{}']\n", skills.display()),
    );
    assert_eq!(
        set_trust_for(home.path(), &user, project.path(), true),
        Ok(Vec::new())
    );
}

#[test]
fn a_project_catalog_symlinked_outside_the_repository_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("a/SKILL.md"), "outside skill");
    std::fs::create_dir(project.path().join(".otto")).unwrap();
    std::os::unix::fs::symlink(outside.path(), project.path().join(".otto/skills")).unwrap();
    assert_eq!(
        set_trust(home.path(), project.path(), true),
        Err("project executable directory escapes repository".to_string())
    );
}

#[test]
fn an_uninspectable_executable_source_is_an_error() {
    if running_as_root() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let sub = project.path().join(".otto/hooks/sub");
    write(&sub.join("h.sh"), "echo hook");
    // Readable but not searchable: the entry is listed, lstat of it gives EACCES.
    chmod(&sub, 0o600);
    let result = set_trust(home.path(), project.path(), true);
    chmod(&sub, 0o700);
    assert_eq!(
        result,
        Err("cannot inspect project executable source".to_string())
    );
}

#[test]
fn a_symlinked_executable_source_is_refused_as_unsafe() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let hooks = project.path().join(".otto/hooks");
    write(&hooks.join("h.sh"), "echo hook");
    std::os::unix::fs::symlink("h.sh", hooks.join("link.sh")).unwrap();
    assert_eq!(
        set_trust(home.path(), project.path(), true),
        Err(UNSAFE_SOURCES.to_string())
    );
}

/// Writes a file `levels` entries below `root` (`levels - 1` directories).
fn nested_file(root: &Path, levels: usize) -> PathBuf {
    let mut path = root.to_path_buf();
    for level in 1..levels {
        path = path.join(format!("d{level}"));
    }
    let path = path.join("h.sh");
    write(&path, "echo hook");
    path
}

#[test]
fn sources_at_depth_32_are_digested_and_deeper_sources_are_refused() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let file = nested_file(&hooks_dir(project.path()), 32);
    assert_eq!(
        set_trust(home.path(), project.path(), true),
        Ok(vec![file.display().to_string()])
    );
    let deeper = tempfile::tempdir().unwrap();
    nested_file(&hooks_dir(deeper.path()), 33);
    assert_eq!(
        set_trust(home.path(), deeper.path(), true),
        Err(UNSAFE_SOURCES.to_string())
    );
}

#[test]
fn a_source_of_exactly_one_mebibyte_is_digested_and_one_byte_more_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let hooks = hooks_dir(project.path());
    write(&hooks.join("a.bin"), &"a".repeat(MIB));
    assert_eq!(
        set_trust(home.path(), project.path(), true),
        Ok(vec![hooks.join("a.bin").display().to_string()])
    );
    write(&hooks.join("b.bin"), &"b".repeat(MIB + 1));
    assert_eq!(
        set_trust(home.path(), project.path(), true),
        Err("executable source exceeds 1 MiB".to_string())
    );
}

#[test]
fn sources_totalling_exactly_16_mebibytes_are_digested_and_more_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let hooks = hooks_dir(project.path());
    let chunk = "a".repeat(MIB);
    let mut expected = Vec::new();
    for index in 0..16 {
        let path = hooks.join(format!("f{index:02}.bin"));
        write(&path, &chunk);
        expected.push(path.display().to_string());
    }
    assert_eq!(set_trust(home.path(), project.path(), true), Ok(expected));
    write(&hooks.join("f16.bin"), &chunk);
    assert_eq!(
        set_trust(home.path(), project.path(), true),
        Err("project executable sources exceed 16 MiB total".to_string())
    );
}
