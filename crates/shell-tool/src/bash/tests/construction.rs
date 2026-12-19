//! Tests for the workspace-root revalidation in `BashTool::new` and for the
//! `ExcludedCommands` entry accessors.

use super::*;

fn build(workspace: &Workspace) -> Result<(), InvalidConfiguration> {
    BashTool::new(
        workspace,
        Arc::new(FakeExecutor::default()),
        "/bin/sh",
        Vec::new(),
        Duration::from_secs(3),
        1024,
        &[],
    )
    .map(|_| ())
}

/// The root is still a directory that resolves to itself, but the spelling the
/// caller used now resolves to a different directory.
#[test]
fn a_lexical_root_that_now_resolves_elsewhere_is_rejected() {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().join("real");
    let other = base.path().join("other");
    std::fs::create_dir(&real).unwrap();
    std::fs::create_dir(&other).unwrap();
    let link = base.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let workspace = Workspace::new(&link).unwrap();
    assert_eq!(build(&workspace), Ok(()));

    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert_eq!(build(&workspace), Err(InvalidConfiguration));
}

/// The root path and its lexical spelling still resolve to the root, but the
/// root is no longer a directory.
#[test]
fn a_root_replaced_by_a_regular_file_is_rejected() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let workspace = Workspace::new(&root).unwrap();
    assert_eq!(build(&workspace), Ok(()));

    std::fs::remove_dir(&root).unwrap();
    std::fs::write(&root, "not a directory\n").unwrap();
    assert_eq!(build(&workspace), Err(InvalidConfiguration));
}

/// The root path is a directory again, but only through a symbolic link to
/// another directory, so it no longer resolves to itself.
#[test]
fn a_root_replaced_by_a_symlink_to_another_directory_is_rejected() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("workspace");
    let other = base.path().join("other");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&other).unwrap();
    let workspace = Workspace::new(&root).unwrap();
    assert_eq!(build(&workspace), Ok(()));

    std::fs::remove_dir(&root).unwrap();
    std::os::unix::fs::symlink(&other, &root).unwrap();
    assert_eq!(build(&workspace), Err(InvalidConfiguration));
}

#[test]
fn excluded_commands_return_the_current_entries() {
    let list = ExcludedCommands::new(
        Arc::new(FakeExecutor::default()),
        Vec::new(),
        strings(&["acme-cli *", "make deploy"]),
    );
    assert_eq!(list.entries(), strings(&["acme-cli *", "make deploy"]));

    list.set_entries(strings(&["gh *"]));
    assert_eq!(list.entries(), strings(&["gh *"]));

    list.set_entries(Vec::new());
    assert_eq!(list.entries(), Vec::<String>::new());
}
