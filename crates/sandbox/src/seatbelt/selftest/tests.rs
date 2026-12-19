//! Host-side tests for the self-test fixtures: naming, contents checks,
//! detection of a replaced or renamed fixture, cleanup, and the stat checks
//! the fixtures are validated with. None of them runs `sandbox-exec`.

use super::*;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

const ALLOWED: &str = "allowed-read-text";
const DENIED: &str = "denied-text";

/// Three canonical directories standing in for the workspace, the private
/// `TMPDIR` and the profiles directory.
struct Roots {
    _temp: tempfile::TempDir,
    workspace: String,
    temp: String,
    profiles: String,
}

fn canonical(path: &std::path::Path) -> String {
    std::fs::canonicalize(path)
        .expect("canonicalize")
        .to_str()
        .expect("utf-8 path")
        .to_string()
}

fn roots() -> Roots {
    let temp = tempfile::tempdir().expect("temp dir");
    let make = |name: &str| {
        let path = temp.path().join(name);
        std::fs::create_dir(&path).expect("create directory");
        canonical(&path)
    };
    Roots {
        workspace: make("workspace"),
        temp: make("tmp"),
        profiles: make("profiles"),
        _temp: temp,
    }
}

fn prepare(roots: &Roots) -> Fixtures {
    Fixtures::prepare(
        &roots.workspace,
        &roots.temp,
        &roots.profiles,
        ALLOWED,
        DENIED,
    )
    .expect("prepare fixtures")
}

const ALL: [Kind; 5] = [
    Kind::AllowedRead,
    Kind::WorkspaceWrite,
    Kind::AllowedPrivateWrite,
    Kind::DeniedRead,
    Kind::DeniedWrite,
];

/// The names in `directory` that carry the fixture prefix.
fn fixture_entries(directory: &str) -> Vec<String> {
    std::fs::read_dir(directory)
        .expect("read directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("utf-8")
        })
        .filter(|name| name.starts_with(PREFIX))
        .collect()
}

/// Moves the fixture of `kind` to another name in the same directory; the
/// retained descriptor still names the same, unchanged file.
fn rename_away(fixtures: &Fixtures, kind: Kind) -> String {
    let fixture = fixtures.get(kind).expect("fixture");
    let moved = format!("{}-moved", fixture.path());
    std::fs::rename(fixture.path(), &moved).expect("rename fixture");
    moved
}

#[test]
fn prepare_places_each_fixture_under_its_parent_with_a_random_prefixed_name() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let parents = [
        (Kind::AllowedRead, &roots.temp),
        (Kind::WorkspaceWrite, &roots.workspace),
        (Kind::AllowedPrivateWrite, &roots.temp),
        (Kind::DeniedRead, &roots.profiles),
        (Kind::DeniedWrite, &roots.profiles),
    ];
    let mut names = Vec::new();
    for (kind, parent) in parents {
        let fixture = fixtures.get(kind).expect("fixture");
        let name = fixture.name();
        let suffix = name.strip_prefix(PREFIX).expect("prefixed name");
        assert_eq!(suffix.len(), 2 * RANDOM_BYTES, "{kind:?}");
        assert!(
            suffix.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{kind:?}"
        );
        assert_eq!(fixture.path(), format!("{parent}/{name}"), "{kind:?}");
        let metadata = std::fs::symlink_metadata(fixture.path()).expect("fixture metadata");
        assert!(metadata.is_file(), "{kind:?}");
        assert_eq!(metadata.permissions().mode() & 0o7777, MODE, "{kind:?}");
        names.push(name.to_string());
    }
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 5, "every fixture has its own name");
    fixtures.cleanup().expect("cleanup");
}

#[test]
fn prepare_writes_the_given_contents_and_leaves_writable_fixtures_empty() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let expected = [
        (Kind::AllowedRead, ALLOWED),
        (Kind::WorkspaceWrite, ""),
        (Kind::AllowedPrivateWrite, ""),
        (Kind::DeniedRead, DENIED),
        (Kind::DeniedWrite, DENIED),
    ];
    for (kind, contents) in expected {
        let fixture = fixtures.get(kind).expect("fixture");
        assert_eq!(
            std::fs::read_to_string(fixture.path()).expect("read fixture"),
            contents,
            "{kind:?}"
        );
        assert_eq!(fixture.validate_contents(contents), Ok(()), "{kind:?}");
    }
    fixtures.cleanup().expect("cleanup");
}

#[test]
fn fixture_descriptors_are_close_on_exec() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    for kind in ALL {
        let fixture = fixtures.get(kind).expect("fixture");
        for (what, fd) in [
            ("file", fixture.file.as_fd()),
            ("parent", fixture.parent.as_fd()),
        ] {
            let flags = nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_GETFD).expect("F_GETFD");
            assert!(
                nix::fcntl::FdFlag::from_bits_truncate(flags)
                    .contains(nix::fcntl::FdFlag::FD_CLOEXEC),
                "{kind:?} {what} descriptor would be inherited by the probe child"
            );
        }
    }
    fixtures.cleanup().expect("cleanup");
}

#[test]
fn validate_contents_rejects_shorter_longer_and_different_contents() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let fixture = fixtures.get(Kind::AllowedRead).expect("fixture");
    assert_eq!(fixture.validate_contents(ALLOWED), Ok(()));
    // The file holds one byte more than this expectation.
    assert_eq!(
        fixture.validate_contents(&ALLOWED[..ALLOWED.len() - 1]),
        Err(Error)
    );
    assert_eq!(
        fixture.validate_contents(&format!("{ALLOWED}x")),
        Err(Error)
    );
    assert_eq!(
        fixture.validate_contents(&ALLOWED.to_uppercase()),
        Err(Error)
    );
    assert_eq!(fixture.validate_contents(""), Err(Error));
    fixtures.cleanup().expect("cleanup");
}

#[test]
fn validate_contents_fails_when_the_descriptor_cannot_be_read() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let index = fixtures
        .values
        .iter()
        .position(|fixture| fixture.kind == Kind::DeniedRead)
        .expect("fixture");
    // The same inode through a write-only descriptor: every check of the
    // descriptor and the directory entry still passes, and the read fails.
    let write_only = std::fs::OpenOptions::new()
        .write(true)
        .open(fixtures.values[index].path())
        .expect("open write-only");
    fixtures.values[index].file = write_only;
    assert!(fixtures.values[index].trusted());
    assert_eq!(fixtures.values[index].validate_contents(DENIED), Err(Error));
    fixtures.cleanup().expect("cleanup");
}

#[test]
fn a_renamed_fixture_is_no_longer_trusted() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let moved = rename_away(&fixtures, Kind::AllowedRead);
    let fixture = fixtures.get(Kind::AllowedRead).expect("fixture");

    assert!(!fixture.edge_matches());
    assert!(!fixture.trusted());
    assert_eq!(fixture.validate_contents(ALLOWED), Err(Error));
    assert_eq!(fixture.write_probe_arguments(), Err(Error));
    assert_eq!(
        fixtures.validate_before_write_dispatch(&[Kind::WorkspaceWrite, Kind::AllowedRead]),
        Err(Error)
    );
    assert_eq!(
        fixtures.validate_before_write_dispatch(&[Kind::WorkspaceWrite, Kind::DeniedWrite]),
        Ok(())
    );
    assert_eq!(
        fixtures.cleanup(),
        Err(Error),
        "an untrusted fixture fails cleanup"
    );
    // Cleanup still removed every fixture it could trust.
    assert!(fixture_entries(&roots.workspace).is_empty());
    assert!(fixture_entries(&roots.profiles).is_empty());
    assert_eq!(
        fixture_entries(&roots.temp),
        [base(&moved)],
        "only the moved file is left"
    );
}

fn base(path: &str) -> String {
    path.rsplit('/').next().expect("leaf").to_string()
}

#[test]
fn a_fixture_replaced_by_another_file_is_no_longer_trusted() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let fixture = fixtures.get(Kind::DeniedRead).expect("fixture");
    let path = fixture.path().to_string();
    rename_away(&fixtures, Kind::DeniedRead);
    std::fs::write(&path, DENIED).expect("write replacement");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(MODE)).expect("chmod");

    let fixture = fixtures.get(Kind::DeniedRead).expect("fixture");
    assert!(!fixture.trusted());
    assert_eq!(fixture.validate_contents(DENIED), Err(Error));
    assert_eq!(fixtures.cleanup(), Err(Error));
}

#[test]
fn write_probe_arguments_identify_each_fixture_in_order() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let kinds = [Kind::WorkspaceWrite, Kind::AllowedPrivateWrite];
    let arguments = fixtures.write_probe_arguments(&kinds).expect("arguments");
    assert_eq!(arguments.len(), 14);
    for (chunk, kind) in arguments.chunks(7).zip(kinds) {
        let fixture = fixtures.get(kind).expect("fixture");
        let stat = nix::sys::stat::stat(fixture.path()).expect("stat");
        assert_eq!(
            chunk,
            [
                fixture.path().to_string(),
                (stat.st_dev as u64).to_string(),
                stat.st_ino.to_string(),
                u32::from(nix::sys::stat::SFlag::S_IFREG.bits()).to_string(),
                nix::unistd::Uid::effective().as_raw().to_string(),
                MODE.to_string(),
                "1".to_string(),
            ]
        );
    }
    fixtures.cleanup().expect("cleanup");
}

#[test]
fn validate_written_contents_checks_every_listed_fixture() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    let kinds = [Kind::WorkspaceWrite, Kind::AllowedPrivateWrite];
    // Truncating writes keep the inode, as the write probe does.
    std::fs::write(fixtures.get(kinds[0]).expect("fixture").path(), "written")
        .expect("write first");
    assert_eq!(
        fixtures.validate_written_contents(&kinds, "written"),
        Err(Error)
    );
    std::fs::write(fixtures.get(kinds[1]).expect("fixture").path(), "written")
        .expect("write second");
    assert_eq!(
        fixtures.validate_written_contents(&kinds, "written"),
        Ok(())
    );
    assert_eq!(
        fixtures.validate_written_contents(&kinds, "other"),
        Err(Error)
    );
    fixtures.cleanup().expect("cleanup");
}

#[test]
fn cleanup_removes_every_fixture() {
    let roots = roots();
    let mut fixtures = prepare(&roots);
    for directory in [&roots.workspace, &roots.temp, &roots.profiles] {
        assert!(!fixture_entries(directory).is_empty());
    }
    assert_eq!(fixtures.cleanup(), Ok(()));
    for directory in [&roots.workspace, &roots.temp, &roots.profiles] {
        assert!(
            fixture_entries(directory).is_empty(),
            "fixture left in place"
        );
    }
    assert_eq!(fixtures.get(Kind::AllowedRead).err(), Some(Error));
}

/// A 0600 file `name` in `directory`, its descriptor and its identity.
fn plain_file(directory: &str, name: &str) -> (File, nix::sys::stat::FileStat, state::Identity) {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(MODE)
        .open(format!("{directory}/{name}"))
        .expect("create file");
    file.set_permissions(std::fs::Permissions::from_mode(MODE))
        .expect("chmod");
    let stat = state::descriptor_stat(&file).expect("fstat");
    let identity = state::identity_from(&stat);
    (file, stat, identity)
}

#[test]
fn stat_checks_require_kind_mode_link_count_and_identity() {
    let roots = roots();
    let (file, stat, identity) = plain_file(&roots.temp, "subject");
    let (_other, _, other_identity) = plain_file(&roots.temp, "other");
    assert!(valid_stat(&stat, identity));
    assert!(valid_identity_stat(&stat, identity));
    assert!(!valid_stat(&stat, other_identity));
    assert!(!valid_identity_stat(&stat, other_identity));

    file.set_permissions(std::fs::Permissions::from_mode(0o644))
        .expect("chmod");
    let widened = state::descriptor_stat(&file).expect("fstat");
    assert!(
        !valid_stat(&widened, identity),
        "mode 0644 fails the full check"
    );
    assert!(
        valid_identity_stat(&widened, identity),
        "the identity check ignores the permission bits"
    );
    file.set_permissions(std::fs::Permissions::from_mode(MODE))
        .expect("chmod");

    std::fs::hard_link(
        format!("{}/subject", roots.temp),
        format!("{}/link", roots.temp),
    )
    .expect("hard link");
    let linked = state::descriptor_stat(&file).expect("fstat");
    assert_eq!(linked.st_nlink, 2);
    assert!(!valid_stat(&linked, identity));
    assert!(!valid_identity_stat(&linked, identity));

    let directory = nix::sys::stat::stat(roots.profiles.as_str()).expect("stat directory");
    let directory_identity = state::identity_from(&directory);
    assert!(!valid_identity_stat(&directory, directory_identity));
    assert!(!valid_stat(&directory, directory_identity));
}

#[test]
fn edge_checks_require_the_same_parent_path_and_entry() {
    let roots = roots();
    let (file, _, identity) = plain_file(&roots.temp, "subject");
    let parent = state::open_verified_directory(&roots.temp).expect("open parent");

    assert!(edge_identity_matches(
        &parent,
        &roots.temp,
        "subject",
        identity
    ));
    assert!(descriptor_and_edge_match(
        &file,
        &parent,
        &roots.temp,
        "subject",
        identity
    ));

    // A parent path naming another directory than the descriptor.
    assert!(!edge_identity_matches(
        &parent,
        &roots.workspace,
        "subject",
        identity
    ));
    assert!(!descriptor_and_edge_match(
        &file,
        &parent,
        &roots.workspace,
        "subject",
        identity
    ));

    // The entry no longer names the file.
    std::fs::rename(
        format!("{}/subject", roots.temp),
        format!("{}/moved", roots.temp),
    )
    .expect("rename");
    assert!(!edge_identity_matches(
        &parent,
        &roots.temp,
        "subject",
        identity
    ));
    assert!(!descriptor_and_edge_match(
        &file,
        &parent,
        &roots.temp,
        "subject",
        identity
    ));
    // The descriptor alone is still the expected file.
    assert!(valid_stat(
        &state::descriptor_stat(&file).expect("fstat"),
        identity
    ));
}

#[test]
fn write_all_writes_everything_and_reports_an_unwritable_descriptor() {
    let roots = roots();
    let (file, _, _) = plain_file(&roots.temp, "subject");
    assert!(write_all(&file, b"payload"));
    assert_eq!(
        std::fs::read(format!("{}/subject", roots.temp)).expect("read"),
        b"payload"
    );
    let read_only = File::open(format!("{}/subject", roots.temp)).expect("open read-only");
    assert!(!write_all(&read_only, b"more"));
    assert!(write_all(&read_only, b""), "nothing to write is success");
}
