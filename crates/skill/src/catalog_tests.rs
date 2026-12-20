//! Catalog discovery at the documented limits, plugin package skills, and
//! skill files that are not regular files.
//!
//! The name, description and contract limits come from the user manual
//! (`docs/manual/extensions.md`): names are 1..64 characters, descriptions and
//! each contract half 1..1024 characters. [`MAX_SKILL_FILE_BYTES`] is
//! documented as the largest skill file the loader reads.

use std::collections::BTreeSet;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::mpsc;
use std::time::Duration;

use super::*;

fn write_skill(root: &Path, name: &str, description: &str, extra: &str) -> PathBuf {
    let directory = root.join(name);
    std::fs::create_dir_all(&directory).expect("the skill directory is creatable");
    std::fs::write(
        directory.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n{extra}---\nbody of {name}\n"),
    )
    .expect("SKILL.md is writable");
    directory
}

fn discover(root: &Path) -> (Catalog, Vec<String>) {
    Catalog::discover(&[root.to_path_buf()])
}

fn names(catalog: &Catalog) -> Vec<&str> {
    catalog
        .skills()
        .iter()
        .map(|skill| skill.name.as_str())
        .collect()
}

fn make_fifo(path: &Path) {
    nix::unistd::mkfifo(path, nix::sys::stat::Mode::from_bits_truncate(0o600))
        .expect("the FIFO is creatable");
}

/// Runs `operation` on another thread and fails the test when it has not
/// returned after ten seconds. A read-side `open(2)` of a FIFO without
/// `O_NONBLOCK` waits until a writer opens it; before failing, `fifo` is
/// opened for writing so such a blocked reader is released.
fn within_deadline<T: Send + 'static>(
    fifo: &Path,
    operation: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(operation());
    });
    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok(value) => value,
        Err(_) => {
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(nix::fcntl::OFlag::O_NONBLOCK.bits())
                .open(fifo);
            panic!("the operation blocked on the FIFO {}", fifo.display());
        }
    }
}

/// A `SKILL.md` entry that is a directory is not a skill file, so its parent
/// is treated like a directory without one: skipped, with no warning.
#[test]
fn a_skill_file_that_is_a_directory_is_skipped_without_a_warning() {
    let root = tempfile::tempdir().expect("a temporary directory");
    std::fs::create_dir_all(root.path().join("odd").join("SKILL.md")).expect("creatable");
    write_skill(root.path(), "good", "d", "");

    let (catalog, warnings) = discover(root.path());

    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(names(&catalog), ["good"]);
}

#[test]
fn a_catalog_holding_a_skill_is_not_empty() {
    let root = tempfile::tempdir().expect("a temporary directory");
    write_skill(root.path(), "alpha", "d", "");

    let (catalog, warnings) = discover(root.path());

    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!catalog.is_empty());
    assert_eq!(catalog.len(), 1);
}

#[test]
fn without_names_removes_exactly_the_named_skills() {
    let root = tempfile::tempdir().expect("a temporary directory");
    for name in ["alpha", "beta", "gamma"] {
        write_skill(root.path(), name, "d", "");
    }
    let (catalog, warnings) = discover(root.path());
    assert!(warnings.is_empty(), "{warnings:?}");

    let disabled = BTreeSet::from(["beta".to_string(), "absent".to_string()]);
    let remaining = catalog.without_names(&disabled);

    assert_eq!(names(&remaining), ["alpha", "gamma"]);
    assert!(remaining.lookup("beta").is_none());
    assert_eq!(names(&catalog), ["alpha", "beta", "gamma"]);
    let everything = BTreeSet::from(["alpha", "beta", "gamma"].map(String::from));
    assert!(catalog.without_names(&everything).is_empty());
}

#[test]
fn a_name_of_exactly_64_characters_is_accepted() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let name = "a".repeat(64);
    write_skill(root.path(), &name, "d", "");

    let (catalog, warnings) = discover(root.path());

    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(names(&catalog), [name.as_str()]);
}

#[test]
fn a_description_of_exactly_1024_characters_is_accepted() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let description = "d".repeat(1024);
    write_skill(root.path(), "wide", &description, "");

    let (catalog, warnings) = discover(root.path());

    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(
        catalog.lookup("wide").expect("the skill").description,
        description
    );
}

#[test]
fn contract_halves_of_exactly_1024_characters_are_kept() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let input = "i".repeat(1024);
    let output = "o".repeat(1024);
    write_skill(
        root.path(),
        "bounded",
        "d",
        &format!("input: {input}\noutput: {output}\n"),
    );

    let (catalog, warnings) = discover(root.path());

    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(
        catalog.lookup("bounded").expect("the skill").contract,
        Some(Contract { input, output })
    );
}

/// The file is sparse: only the frontmatter and the first body line occupy
/// disk blocks, the rest reads as NUL bytes.
#[test]
fn a_skill_file_of_exactly_the_size_limit_loads_in_full() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let directory = root.path().join("large");
    std::fs::create_dir(&directory).expect("creatable");
    let path = directory.join("SKILL.md");
    let frontmatter = "---\nname: large\ndescription: d\n---\n";
    std::fs::write(&path, format!("{frontmatter}body\n")).expect("writable");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("the file is writable")
        .set_len(MAX_SKILL_FILE_BYTES)
        .expect("the file is resizable");
    let skill = Skill {
        name: "large".into(),
        description: "d".into(),
        contract: None,
        directory,
        path,
    };

    let body = load(&skill).expect("a file of exactly the limit is read");

    assert!(body.starts_with("body\n"), "{:?}", &body[..16]);
    assert_eq!(
        body.len() as u64,
        MAX_SKILL_FILE_BYTES - frontmatter.len() as u64
    );
}

#[test]
fn extend_plugin_adds_package_skills_under_the_plugin_name() {
    let workspace = tempfile::tempdir().expect("a temporary directory");
    write_skill(workspace.path(), "zeta", "local", "");
    let (mut catalog, warnings) = discover(workspace.path());
    assert!(warnings.is_empty(), "{warnings:?}");
    let package = tempfile::tempdir().expect("a temporary directory");
    let skills = package.path().join("skills");
    write_skill(&skills, "beta", "second", "");
    write_skill(
        &skills,
        "alpha",
        "first",
        "input: a path\noutput: a summary\n",
    );

    let warnings = catalog.extend_plugin(
        "docs",
        package.path(),
        &[PathBuf::from("skills/beta"), PathBuf::from("skills/alpha")],
    );

    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(names(&catalog), ["docs:alpha", "docs:beta", "zeta"]);
    let alpha = catalog.lookup("docs:alpha").expect("the plugin skill");
    assert_eq!(
        alpha,
        &Skill {
            name: "docs:alpha".into(),
            description: "first".into(),
            contract: Some(Contract {
                input: "a path".into(),
                output: "a summary".into(),
            }),
            directory: skills.join("alpha"),
            path: skills.join("alpha").join("SKILL.md"),
        }
    );
    assert_eq!(load(alpha).expect("the body loads"), "body of alpha\n");
}

#[test]
fn extend_plugin_reports_a_missing_package_a_missing_path_and_a_duplicate() {
    let package = tempfile::tempdir().expect("a temporary directory");
    write_skill(&package.path().join("skills"), "alpha", "first", "");
    let mut catalog = Catalog::default();

    let missing_package = catalog.extend_plugin(
        "docs",
        &package.path().join("absent"),
        &[PathBuf::from("skills/alpha")],
    );
    assert_eq!(missing_package, ["plugin docs: cannot open skill package"]);
    assert!(catalog.is_empty());

    let first = catalog.extend_plugin("docs", package.path(), &[PathBuf::from("skills/alpha")]);
    assert_eq!(first, Vec::<String>::new());

    let second = catalog.extend_plugin(
        "docs",
        package.path(),
        &[
            PathBuf::from("skills/alpha"),
            PathBuf::from("skills/missing"),
        ],
    );
    assert_eq!(
        second,
        [
            "duplicate plugin skill docs:alpha",
            "plugin docs: invalid skill path skills/missing",
        ]
    );
    assert_eq!(names(&catalog), ["docs:alpha"]);
}

/// Package content is untrusted. A listed skill path that is a FIFO is
/// refused with one warning instead of an `open(2)` that waits for a writer.
#[test]
fn a_plugin_skill_path_that_is_a_fifo_warns_without_blocking() {
    let package = tempfile::tempdir().expect("a temporary directory");
    std::fs::create_dir(package.path().join("skills")).expect("creatable");
    let fifo = package.path().join("skills").join("pipe");
    make_fifo(&fifo);
    let package_path = package.path().to_path_buf();

    let (catalog, warnings) = within_deadline(&fifo, move || {
        let mut catalog = Catalog::default();
        let warnings =
            catalog.extend_plugin("docs", &package_path, &[PathBuf::from("skills/pipe")]);
        (catalog, warnings)
    });

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(names(&catalog), Vec::<&str>::new());
}

/// A plugin `SKILL.md` that is a FIFO is refused as not a regular file
/// instead of an `open(2)` that waits for a writer.
#[test]
fn a_plugin_skill_file_that_is_a_fifo_is_refused_without_blocking() {
    let package = tempfile::tempdir().expect("a temporary directory");
    let directory = package.path().join("skills").join("piped");
    std::fs::create_dir_all(&directory).expect("creatable");
    let fifo = directory.join("SKILL.md");
    make_fifo(&fifo);
    let package_path = package.path().to_path_buf();

    let (catalog, warnings) = within_deadline(&fifo, move || {
        let mut catalog = Catalog::default();
        let warnings =
            catalog.extend_plugin("docs", &package_path, &[PathBuf::from("skills/piped")]);
        (catalog, warnings)
    });

    assert_eq!(
        warnings,
        [format!(
            "skill {}: not a regular file: SKILL.md",
            fifo.display()
        )]
    );
    assert_eq!(names(&catalog), Vec::<&str>::new());
}
