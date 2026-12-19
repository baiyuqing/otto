//! Unit tests for profile writes, scoped profiles and close on a created tree.

use super::*;
use crate::seatbelt::state::tests::{assert_no_leaves, chmod, make_directory, symlink, temp_base};
use nix::fcntl::{FcntlArg, FdFlag};

/// A workspace and cache base beneath one temporary directory.
struct Bases {
    _directory: tempfile::TempDir,
    base: String,
    workspace: String,
    cache: String,
}

fn bases() -> Bases {
    let (directory, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    Bases {
        _directory: directory,
        base,
        workspace,
        cache,
    }
}

fn read(path: &str) -> Vec<u8> {
    std::fs::read(path).expect("read file")
}

/// A second link to the profile is refused before the file is truncated, so
/// a write cannot reach a file outside the tree through a shared inode.
#[test]
fn write_profile_refuses_a_profile_with_a_second_link() {
    let bases = bases();
    let state = create(&bases.workspace, &bases.cache).expect("create state");
    std::fs::write(&state.profile_path, b"original").expect("seed profile");
    let link = profile::join(&bases.base, "outside-link.sb");
    std::fs::hard_link(&state.profile_path, &link).expect("link profile");

    assert_eq!(state.write_profile(b"replacement"), Err(Error::Create));
    assert_eq!(
        read(&link),
        b"original",
        "a profile with a second link was written"
    );

    std::fs::remove_file(&link).expect("remove link");
    state.write_profile(b"replacement").expect("write profile");
    assert_eq!(read(&state.profile_path), b"replacement");
    state.close().expect("close state");
}

/// An `lstat` hook that, once armed, runs `action` for the path `target`
/// instead of the real `lstat`.
type LstatAction = dyn Fn(&str) -> Result<Facts, Error> + Send + Sync;

struct LstatSwitch {
    target: Mutex<Option<String>>,
    action: Box<LstatAction>,
}

impl LstatSwitch {
    fn new(action: impl Fn(&str) -> Result<Facts, Error> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            target: Mutex::new(None),
            action: Box::new(action),
        })
    }

    fn arm(&self, target: &str) {
        *self.target.lock().expect("target") = Some(target.to_string());
    }

    fn disarm(&self) {
        *self.target.lock().expect("target") = None;
    }

    fn operations(switch: &Arc<Self>) -> Operations {
        let switch = switch.clone();
        Operations {
            lstat: Arc::new(move |path| {
                let armed = switch.target.lock().expect("target").as_deref() == Some(path);
                if armed {
                    (switch.action)(path)
                } else {
                    lstat_facts(path)
                }
            }),
            ..Operations::default()
        }
    }
}

/// The root entry is checked again right before the truncation: a root that
/// moves away after the path checks is not written.
#[test]
fn write_profile_rechecks_the_root_entry_after_the_path_checks() {
    let bases = bases();
    let switch = LstatSwitch::new(|path| {
        let moved = format!("{path}.moved");
        std::fs::rename(path, &moved).expect("move root");
        lstat_facts(&moved)
    });
    let state = create_with_operations(
        &bases.workspace,
        &bases.cache,
        &LstatSwitch::operations(&switch),
    )
    .expect("create state");
    let root = state.root_text.clone();
    let moved = format!("{root}.moved");
    switch.arm(&root);

    assert_eq!(state.write_profile(b"replacement"), Err(Error::Create));
    switch.disarm();
    assert!(
        read(&profile::join(&moved, "profiles/profile.sb")).is_empty(),
        "a profile whose root entry moved was written"
    );

    std::fs::rename(&moved, &root).expect("restore root");
    state.close().expect("close state");
    assert_no_leaves(&bases.cache);
}

#[test]
fn write_profile_refuses_when_the_root_path_names_another_object() {
    let bases = bases();
    let switch = LstatSwitch::new(|_| {
        Ok(Facts {
            symlink: false,
            directory: true,
            identity: Identity::default(),
        })
    });
    let state = create_with_operations(
        &bases.workspace,
        &bases.cache,
        &LstatSwitch::operations(&switch),
    )
    .expect("create state");
    switch.arm(&state.root_text.clone());

    assert_eq!(state.write_profile(b"replacement"), Err(Error::Create));
    assert!(
        read(&state.profile_path).is_empty(),
        "the profile was written"
    );

    switch.disarm();
    state.write_profile(b"replacement").expect("write profile");
    state.close().expect("close state");
}

/// A cache base path replaced by a symlink to the same directory no longer
/// names the retained parent descriptor without following a link: writes are
/// refused and close reports the cleanup failure.
#[test]
fn a_cache_base_path_replaced_by_a_symlink_fails_write_and_close() {
    let bases = bases();
    let state = create(&bases.workspace, &bases.cache).expect("create state");
    let moved = format!("{}-moved", bases.cache);
    std::fs::rename(&bases.cache, &moved).expect("move cache base");
    symlink(&moved, &bases.cache);

    assert_eq!(state.write_profile(b"replacement"), Err(Error::Create));
    let moved_profile = profile::join(&moved, &state.profile_path[bases.cache.len() + 1..]);
    assert!(read(&moved_profile).is_empty(), "the profile was written");
    assert_eq!(state.close(), Err(Error::Cleanup));

    std::fs::remove_file(&bases.cache).expect("remove symlink");
    let _ = std::fs::remove_dir_all(&moved);
}

/// Each recorded path is checked against the fixed shape construction built.
/// A state whose path fields no longer have that shape is not written.
#[test]
fn write_profile_refuses_a_state_whose_recorded_paths_changed() {
    type Tamper = fn(&mut State, &str);
    let cases: [(&str, Tamper); 4] = [
        ("root parent", |state, _| {
            state.root_parent = format!("{}/.", state.root_parent)
        }),
        ("temp", |state, base| {
            state.directories.temp = profile::join(base, "elsewhere-tmp").into()
        }),
        ("cache", |state, base| {
            state.directories.cache = profile::join(base, "elsewhere-cache").into()
        }),
        ("profile path", |state, base| {
            state.profile_path = profile::join(base, "elsewhere.sb")
        }),
    ];

    for (name, tamper) in cases {
        let bases = bases();
        let mut state = create(&bases.workspace, &bases.cache).expect("create state");
        let profile_path = state.profile_path.clone();
        let snapshot = (
            state.root_parent.clone(),
            state.directories.temp.clone(),
            state.directories.cache.clone(),
            state.profile_path.clone(),
        );
        tamper(&mut state, &bases.base);

        assert_eq!(
            state.write_profile(b"replacement"),
            Err(Error::Create),
            "{name}: a changed path was accepted"
        );
        assert!(
            read(&profile_path).is_empty(),
            "{name}: the profile was written"
        );

        (
            state.root_parent,
            state.directories.temp,
            state.directories.cache,
            state.profile_path,
        ) = snapshot;
        state
            .write_profile(b"replacement")
            .expect("write restored state");
        state.close().expect("close restored state");
        assert_no_leaves(&bases.cache);
    }
}

/// The retained root descriptor is checked before the `ProfileWrite` and
/// `Cleanup` events fire. A root whose mode changed is refused even if the
/// mode is put back after that point.
#[test]
fn a_root_with_another_mode_is_refused_before_the_events_fire() {
    let bases = bases();
    let armed = Arc::new(Mutex::new(false));
    let hook_armed = armed.clone();
    let operations = Operations {
        event: Some(Arc::new(move |event: &Event| {
            let fix = matches!(event.kind, EventKind::ProfileWrite | EventKind::Cleanup);
            if fix && *hook_armed.lock().expect("armed") {
                chmod(&event.path, 0o700);
            }
        })),
        ..Operations::default()
    };
    let state =
        create_with_operations(&bases.workspace, &bases.cache, &operations).expect("create state");
    let root = state.root_text.clone();
    *armed.lock().expect("armed") = true;

    chmod(&root, 0o755);
    assert_eq!(state.write_profile(b"replacement"), Err(Error::Create));
    chmod(&root, 0o700);
    assert!(
        read(&state.profile_path).is_empty(),
        "the profile was written"
    );

    chmod(&root, 0o755);
    let closed = state.close();
    chmod(&root, 0o700);
    assert_eq!(closed, Err(Error::Cleanup));
    assert!(
        std::fs::symlink_metadata(profile::join(&root, "profiles/profile.sb")).is_ok(),
        "a root with another mode was removed"
    );
    std::fs::remove_dir_all(&root).expect("remove tree");
}

#[test]
fn scoped_profiles_accept_only_scope_number_leaves() {
    let bases = bases();
    let state = create(&bases.workspace, &bases.cache).expect("create state");
    for leaf in [
        "other.sb",
        "scope-.sb",
        "scope-1a.sb",
        "scope-1",
        "profile.sb",
        "../scope-1.sb",
    ] {
        assert_eq!(
            state.create_scoped_profile(leaf, b"scoped"),
            Err(Error::Create),
            "{leaf:?} was accepted"
        );
        if leaf != "profile.sb" {
            assert!(
                std::fs::symlink_metadata(profile::join(&state.profiles, leaf)).is_err(),
                "{leaf:?} was created"
            );
        }
    }
    assert_eq!(
        state.remove_scoped_profile("profile.sb"),
        Err(Error::Cleanup)
    );
    assert!(
        read(&state.profile_path).is_empty(),
        "the generated profile was changed"
    );

    let path = state
        .create_scoped_profile("scope-12.sb", b"scoped")
        .expect("create scoped profile");
    assert_eq!(path, profile::join(&state.profiles, "scope-12.sb"));
    assert_eq!(read(&path), b"scoped");
    let mode = std::fs::symlink_metadata(&path)
        .expect("lstat scoped")
        .permissions();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode) & 0o7777,
        0o600
    );

    assert_eq!(
        state.create_scoped_profile("scope-12.sb", b"other"),
        Err(Error::Create),
        "an existing scoped profile was reused"
    );
    assert_eq!(
        read(&path),
        b"scoped",
        "an existing scoped profile was overwritten"
    );

    state
        .remove_scoped_profile("scope-12.sb")
        .expect("remove scoped profile");
    assert!(
        std::fs::symlink_metadata(&path).is_err(),
        "the scoped profile remains"
    );
    state
        .remove_scoped_profile("scope-12.sb")
        .expect("remove a missing scoped profile");
    state.close().expect("close state");
}

/// Every profile descriptor handed to `close_fd` was opened with
/// `O_CLOEXEC`, so it cannot leak into a concurrently spawned child.
#[test]
fn profile_writes_open_their_descriptors_with_close_on_exec() {
    let bases = bases();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let operations = Operations {
        close_fd: Arc::new(move |fd: OwnedFd| {
            let flags = nix::fcntl::fcntl(&fd, FcntlArg::F_GETFD).expect("F_GETFD");
            recorded
                .lock()
                .expect("seen")
                .push(FdFlag::from_bits_truncate(flags).contains(FdFlag::FD_CLOEXEC));
            nix::unistd::close(fd)
        }),
        ..Operations::default()
    };
    let state =
        create_with_operations(&bases.workspace, &bases.cache, &operations).expect("create state");
    seen.lock().expect("seen").clear();

    state.write_profile(b"profile").expect("write profile");
    state
        .create_scoped_profile("scope-1.sb", b"scoped")
        .expect("create scoped profile");
    assert_eq!(
        *seen.lock().expect("seen"),
        [true, true],
        "write_profile, create_scoped_profile"
    );
    state.close().expect("close state");
}
