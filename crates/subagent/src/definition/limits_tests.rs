//! Boundary values of the `AGENT.md` loader: the write policy spellings, the
//! name and file size limits, the `tools` item alphabet, root errors and
//! unreadable files.

use super::*;

fn write_raw_agent(root: &Path, directory_name: &str, content: &str) -> PathBuf {
    let directory = root.join(directory_name);
    std::fs::create_dir_all(&directory).expect("the agent directory is creatable");
    std::fs::write(directory.join("AGENT.md"), content).expect("AGENT.md is writable");
    directory
}

#[test]
fn every_write_policy_spelling_parses_to_its_variant() {
    for policy in [
        WritePolicy::ReadOnly,
        WritePolicy::ProposeOnly,
        WritePolicy::SingleWriter,
        WritePolicy::OwnedPaths,
    ] {
        assert_eq!(policy.as_str().parse::<WritePolicy>(), Ok(policy));
    }
    assert_eq!(
        "single-writer".parse::<WritePolicy>(),
        Err(
            r#"write_policy must be "read_only", "propose_only", "single_writer", or "owned_paths""#
                .to_string()
        )
    );
}

#[test]
fn an_explicit_single_writer_policy_is_loaded() {
    let root = tempfile::tempdir().expect("a temporary directory");
    write_raw_agent(
        root.path(),
        "writer",
        "---\nname: writer\ndescription: d\nwrite_policy: single_writer\n---\nbody\n",
    );

    let (catalog, warnings) = Catalog::discover(&[root.path().to_path_buf()]);

    assert!(warnings.is_empty(), "warnings = {warnings:?}");
    let writer = catalog.lookup("writer").expect("the writer definition");
    assert_eq!(writer.write_policy, WritePolicy::SingleWriter);
}

/// A root that exists but is not a directory is an unreadable root: one
/// warning naming it, and no definitions. Only a missing root is silent.
#[test]
fn a_root_that_is_a_regular_file_produces_one_warning() {
    let parent = tempfile::tempdir().expect("a temporary directory");
    let file_root = parent.path().join("agents");
    std::fs::write(&file_root, "not a directory").expect("the file is writable");

    let (catalog, warnings) = Catalog::discover(std::slice::from_ref(&file_root));

    assert!(catalog.is_empty());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with(&format!("agents root {}: ", file_root.display())),
        "{warnings:?}"
    );
}

#[test]
fn is_empty_reflects_the_number_of_definitions() {
    assert!(Catalog::default().is_empty());
    assert_eq!(Catalog::default().len(), 0);

    let catalog = Catalog::from_definitions(vec![Definition {
        name: "one".into(),
        ..Definition::default()
    }]);
    assert!(!catalog.is_empty());
    assert_eq!(catalog.len(), 1);
}

/// A name of exactly 64 characters is valid; 65 characters is not.
#[test]
fn the_agent_name_limit_is_64_characters_inclusive() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let longest = "a".repeat(64);
    let too_long = "b".repeat(65);
    for name in [&longest, &too_long] {
        write_raw_agent(
            root.path(),
            name,
            &format!("---\nname: {name}\ndescription: d\n---\nbody\n"),
        );
    }

    let (catalog, warnings) = Catalog::discover(&[root.path().to_path_buf()]);

    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog.definitions()[0].name, longest);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].ends_with(&format!("AGENT.md: name {too_long:?} is invalid")),
        "{warnings:?}"
    );
}

/// The `tools` item alphabet is `[a-z0-9_]`: digits and underscores are valid
/// on their own, not only next to lowercase letters.
#[test]
fn tools_items_may_hold_digits_and_underscores() {
    let root = tempfile::tempdir().expect("a temporary directory");
    write_raw_agent(
        root.path(),
        "x",
        "---\nname: x\ndescription: d\ntools: read_file, web2, 42, _\n---\nbody\n",
    );

    let (catalog, warnings) = Catalog::discover(&[root.path().to_path_buf()]);

    assert!(warnings.is_empty(), "warnings = {warnings:?}");
    assert_eq!(
        catalog.lookup("x").expect("x").tools,
        Some(vec![
            "read_file".to_string(),
            "web2".to_string(),
            "42".to_string(),
            "_".to_string(),
        ])
    );
}

const HEADER: &str = "---\nname: big\ndescription: d\n---\n";

/// Writes an `AGENT.md` of exactly `length` bytes: `HEADER`, `body`, then
/// NUL bytes as a sparse tail.
fn write_sized_agent(root: &Path, length: u64) -> PathBuf {
    let directory = write_raw_agent(root, "big", &format!("{HEADER}body\n"));
    std::fs::OpenOptions::new()
        .write(true)
        .open(directory.join("AGENT.md"))
        .expect("AGENT.md is writable")
        .set_len(length)
        .expect("the file is extendable");
    directory
}

/// A file of exactly `MAX_AGENT_FILE_BYTES` is read whole: the limit is the
/// largest accepted size.
#[test]
fn an_agent_file_of_exactly_the_limit_is_read_whole() {
    let root = tempfile::tempdir().expect("a temporary directory");
    write_sized_agent(root.path(), MAX_AGENT_FILE_BYTES);

    let (catalog, warnings) = Catalog::discover(&[root.path().to_path_buf()]);

    assert!(warnings.is_empty(), "warnings = {warnings:?}");
    let body = &catalog.lookup("big").expect("the big definition").body;
    let header_bytes = HEADER.len() as u64;
    // The body is "body\n" followed by NUL bytes; trimming removes no NUL.
    assert_eq!(body.len() as u64, MAX_AGENT_FILE_BYTES - header_bytes);
    assert!(body.starts_with("body\n\0"));
    assert!(body.ends_with('\0'));
}

/// A file one byte over the limit is rejected from its metadata, and the
/// warning names its size.
#[test]
fn an_agent_file_one_byte_over_the_limit_names_its_size() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let directory = write_sized_agent(root.path(), MAX_AGENT_FILE_BYTES + 1);

    let (catalog, warnings) = Catalog::discover(&[root.path().to_path_buf()]);

    assert!(catalog.is_empty());
    assert_eq!(
        warnings,
        [format!(
            "{}: file is too large ({} bytes); maximum is {MAX_AGENT_FILE_BYTES} bytes",
            directory.join("AGENT.md").display(),
            MAX_AGENT_FILE_BYTES + 1
        )]
    );
}

/// An `AGENT.md` that exists but cannot be opened is a reportable failure,
/// not a silent skip: only a missing file or an escaping link is skipped.
#[test]
fn an_unreadable_agent_file_produces_one_warning() {
    use std::os::unix::fs::PermissionsExt;

    if nix::unistd::geteuid().is_root() {
        // The superuser opens a mode 000 file, so the case cannot be built.
        return;
    }
    let root = tempfile::tempdir().expect("a temporary directory");
    let directory = write_raw_agent(
        root.path(),
        "locked",
        "---\nname: locked\ndescription: d\n---\nbody\n",
    );
    let agent_path = directory.join("AGENT.md");
    std::fs::set_permissions(&agent_path, std::fs::Permissions::from_mode(0o000))
        .expect("the mode is settable");

    let (catalog, warnings) = Catalog::discover(&[root.path().to_path_buf()]);

    std::fs::set_permissions(&agent_path, std::fs::Permissions::from_mode(0o600))
        .expect("the mode is restorable");
    assert!(catalog.is_empty());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with(&format!("{}: ", agent_path.display())),
        "{warnings:?}"
    );
}
