//! Discovery tests: managed policy checks, bounded reads, Git boundaries, user
//! file loading, catalog roots, hook command sources and instruction budgets.
use super::tests::write;
use super::*;
use std::os::unix::fs::PermissionsExt;

const NOT_ADMIN: &str = "managed policy must be administrator-owned and not user-writable";
const USER_UNAVAILABLE: &str = "user configuration is unavailable";

fn running_as_root() -> bool {
    nix::unistd::Uid::effective().is_root()
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap()
}

#[test]
fn policy_inspection_errors_other_than_absence_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("file"), "");
    // A regular file used as a directory gives ENOTDIR, not NotFound.
    assert_eq!(
        policy_at(&dir.path().join("file/policy.toml")),
        Err("cannot inspect managed policy".to_string())
    );
}

#[test]
fn user_owned_policy_with_valid_contents_is_refused() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("policy.toml");
    let text = "allow_project_executables = false\n";
    write(&path, text);
    chmod(&path, 0o644);
    chmod(dir.path(), 0o700);
    // The contents parse, so only the ownership check can refuse this file.
    assert!(toml::from_str::<ManagedPolicy>(text).is_ok());
    assert_eq!(policy_at(&path), Err(NOT_ADMIN.to_string()));
}

#[test]
fn root_owned_ancestors_are_admitted_and_the_policy_must_be_a_regular_file() {
    // `/usr` and `/` are root-owned and not group- or other-writable on macOS
    // and Linux, so the ownership loop passes and the directory is rejected
    // by the regular-file check of the bounded read.
    assert_eq!(
        policy_at(Path::new("/usr")),
        Err("configuration is not a regular file".to_string())
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_root_owned_symlink_in_the_policy_path_is_refused() {
    // On macOS `/etc` is a root-owned symlink to `private/etc`.
    assert_eq!(policy_at(Path::new("/etc")), Err(NOT_ADMIN.to_string()));
}

#[test]
fn project_reads_admit_exactly_one_mebibyte_and_refuse_one_byte_more() {
    let dir = tempfile::tempdir().unwrap();
    let exact = "a".repeat(1024 * 1024);
    write(&dir.path().join("exact.toml"), &exact);
    assert_eq!(project_read(dir.path(), "exact.toml"), Ok(Some(exact)));
    write(&dir.path().join("over.toml"), &"a".repeat(1024 * 1024 + 1));
    assert_eq!(
        project_read(dir.path(), "over.toml"),
        Err("configuration exceeds 1 MiB".to_string())
    );
}

#[test]
fn project_read_reports_inspection_errors_other_than_absence() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("file");
    write(&base, "");
    assert_eq!(
        project_read(&base, "config.toml"),
        Err(format!(
            "cannot inspect {}",
            base.join("config.toml").display()
        ))
    );
}

#[test]
fn an_uninspectable_git_marker_fails_discovery() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir(&workspace).unwrap();
    // Without search permission on the workspace, lstat of `ws/.git` gives EACCES.
    chmod(&workspace, 0o600);
    let result = directories(&workspace);
    chmod(&workspace, 0o700);
    assert_eq!(result, Err("cannot inspect project boundary".to_string()));
}

#[test]
fn load_user_returns_the_user_file_values_and_source() {
    let home = tempfile::tempdir().unwrap();
    let user = home.path().join("config.toml");
    write(&user, "[ui]\nmode = 'repl'\n");
    let file = load_user(home.path(), &user, true).unwrap();
    assert_eq!(file.ui.mode, "repl");
    assert_eq!(file.user_source, Some(user.display().to_string()));
    assert_eq!(
        file.user_values,
        Some(toml::from_str::<toml::Table>("[ui]\nmode = 'repl'\n").unwrap())
    );
}

#[test]
fn load_user_treats_a_missing_file_as_empty_only_when_not_explicit() {
    let home = tempfile::tempdir().unwrap();
    let user = home.path().join("absent.toml");
    let file = load_user(home.path(), &user, false).unwrap();
    assert_eq!(file.user_values, Some(toml::Table::new()));
    assert_eq!(file.user_source, Some(user.display().to_string()));
    assert_eq!(
        load_user(home.path(), &user, true),
        Err(USER_UNAVAILABLE.to_string())
    );
    // A directory in place of the file is an error even when not explicit.
    let directory = home.path().join("directory.toml");
    std::fs::create_dir(&directory).unwrap();
    assert_eq!(
        load_user(home.path(), &directory, false),
        Err(USER_UNAVAILABLE.to_string())
    );
}

#[test]
fn layered_load_refuses_a_missing_explicit_file_and_an_unreadable_user_path() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let absent = home.path().join("absent.toml");
    let loaded = load_with_policy(home.path(), &absent, false, project.path(), None).unwrap();
    assert_eq!(loaded.file.user_values, Some(toml::Table::new()));
    assert_eq!(
        load_with_policy(home.path(), &absent, true, project.path(), None).err(),
        Some(USER_UNAVAILABLE.to_string())
    );
    let directory = home.path().join("directory.toml");
    std::fs::create_dir(&directory).unwrap();
    assert_eq!(
        load_with_policy(home.path(), &directory, false, project.path(), None).err(),
        Some(USER_UNAVAILABLE.to_string())
    );
}

#[test]
fn default_agent_catalogs_add_each_project_directory_when_trusted() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let file = File {
        project_executables: Some(true),
        ..Default::default()
    };
    let user_root = home.path().join(".otto/agents").display().to_string();
    let roots = catalog_roots(
        &file,
        home.path(),
        project.path(),
        std::slice::from_ref(&user_root),
        "agents",
    )
    .unwrap();
    assert_eq!(
        roots,
        vec![
            user_root,
            canonical(project.path())
                .join(".otto/agents")
                .display()
                .to_string()
        ]
    );
}

#[test]
fn untrusted_custom_catalogs_keep_roots_outside_the_project_and_under_the_user_root() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut file = File {
        project_executables: Some(false),
        ..Default::default()
    };
    file.skills.paths = Some(vec!["custom".into()]);
    let outside_root = outside.path().join("skills").display().to_string();
    let inside_root = project.path().join("custom").display().to_string();
    let user_root = home.path().join(".otto/skills/extra").display().to_string();
    let configured = [outside_root.clone(), inside_root, user_root.clone()];
    assert_eq!(
        catalog_roots(&file, home.path(), project.path(), &configured, "skills").unwrap(),
        vec![outside_root, user_root]
    );
}

#[test]
fn command_sources_keep_existing_files_and_symlinks_inside_the_workspace() {
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write(&workspace.path().join("run.sh"), "#!/bin/sh\n");
    std::os::unix::fs::symlink("run.sh", workspace.path().join("link.sh")).unwrap();
    std::fs::create_dir(workspace.path().join("dir")).unwrap();
    let tool = outside.path().join("tool.sh");
    write(&tool, "#!/bin/sh\n");
    let hooks: otto_config::plugins::Hooks = toml::from_str(&format!(
        "[[before_tool]]\ncommand = ['run.sh', 'missing.sh', 'dir', 'link.sh', '{}']\n",
        tool.display()
    ))
    .unwrap();
    assert_eq!(
        command_sources(&hooks, workspace.path()),
        vec![
            workspace.path().join("run.sh"),
            workspace.path().join("link.sh")
        ]
    );
}

#[test]
fn instruction_budgets_admit_files_at_exactly_the_limits() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    write(&project.path().join(".git"), "gitdir: /gitdir");
    let text = "x".repeat(16384);
    write(&home.path().join(".config/otto/AGENTS.md"), &text);
    write(&project.path().join("AGENTS.md"), &text);
    write(&project.path().join("a/AGENTS.md"), &text);
    write(&project.path().join("a/b/AGENTS.md"), &text);
    // Four files of 16 KiB each: 64 KiB in total, both budgets exactly reached.
    let files = instruction_files(home.path(), &project.path().join("a/b")).unwrap();
    let root = canonical(project.path());
    assert_eq!(
        files,
        vec![
            (
                home.path()
                    .join(".config/otto/AGENTS.md")
                    .display()
                    .to_string(),
                text.clone()
            ),
            (root.join("AGENTS.md").display().to_string(), text.clone()),
            (root.join("a/AGENTS.md").display().to_string(), text.clone()),
            (root.join("a/b/AGENTS.md").display().to_string(), text),
        ]
    );
}
