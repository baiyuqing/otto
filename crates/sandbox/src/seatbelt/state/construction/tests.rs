//! Unit tests for state tree construction and its construction-time checks.

use super::*;
use crate::seatbelt::state::tests::{
    assert_no_leaves, make_directory, make_file, once_on, symlink, temp_base, text,
};
use nix::fcntl::{FcntlArg, FdFlag};

fn has_cloexec<Fd: AsFd>(fd: Fd) -> bool {
    let flags = nix::fcntl::fcntl(fd, FcntlArg::F_GETFD).expect("F_GETFD");
    FdFlag::from_bits_truncate(flags).contains(FdFlag::FD_CLOEXEC)
}

/// Operations whose `canonicalize` returns `canonical` and whose `lstat`
/// reports a real directory, both counting their calls.
fn fake_operations(canonical: &'static str, calls: &Arc<Mutex<Vec<&'static str>>>) -> Operations {
    let canonicalize_calls = calls.clone();
    let lstat_calls = calls.clone();
    Operations {
        canonicalize: Arc::new(move |_| {
            canonicalize_calls
                .lock()
                .expect("calls")
                .push("canonicalize");
            Ok(canonical.to_string())
        }),
        lstat: Arc::new(move |_| {
            lstat_calls.lock().expect("calls").push("lstat");
            Ok(Facts {
                symlink: false,
                directory: true,
                identity: Identity {
                    device: 1,
                    inode: 2,
                },
            })
        }),
        ..Operations::default()
    }
}

#[test]
fn canonical_state_directory_rejects_a_relative_or_unclean_input_before_resolving_it() {
    for input in ["relative/cache", "/cache/./base", "/cache/base/", ""] {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let operations = fake_operations("/cache/base", &calls);
        assert_eq!(
            canonical_state_directory(input, &operations).map(|(path, _)| path),
            Err(Error::Create),
            "{input:?} was accepted"
        );
        assert!(
            calls.lock().expect("calls").is_empty(),
            "{input:?} was resolved"
        );
    }
    let calls = Arc::new(Mutex::new(Vec::new()));
    let operations = fake_operations("/cache/base", &calls);
    let (path, facts) =
        canonical_state_directory("/cache/alias", &operations).expect("valid input");
    assert_eq!(path, "/cache/base");
    assert_eq!(
        facts.identity,
        Identity {
            device: 1,
            inode: 2
        }
    );
    assert_eq!(*calls.lock().expect("calls"), ["canonicalize", "lstat"]);
}

#[test]
fn canonical_state_directory_rejects_a_relative_or_unclean_canonical_path() {
    for canonical in ["relative/cache", "/cache/./base", "/cache/base/", ""] {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let operations = fake_operations(canonical, &calls);
        assert_eq!(
            canonical_state_directory("/cache/alias", &operations).map(|(path, _)| path),
            Err(Error::Create),
            "canonical {canonical:?} was accepted"
        );
        assert_eq!(
            *calls.lock().expect("calls"),
            ["canonicalize"],
            "canonical {canonical:?} was examined with lstat"
        );
    }
}

#[test]
fn canonical_state_directory_rejects_a_regular_file() {
    let (_base, base) = temp_base();
    let file = make_file(&profile::join(&base, "file"), 0o600);
    assert_eq!(
        canonical_state_directory(&file, &Operations::default()).map(|(path, _)| path),
        Err(Error::Create)
    );
    let directory = make_directory(&profile::join(&base, "directory"), 0o700);
    let (path, facts) =
        canonical_state_directory(&directory, &Operations::default()).expect("directory");
    assert_eq!(path, directory);
    assert!(facts.directory && !facts.symlink);
}

#[test]
fn open_state_directory_path_requires_an_absolute_path_and_sets_close_on_exec() {
    let (_base, base) = temp_base();
    let relative = base.trim_start_matches('/');
    assert!(
        open_state_directory_path(relative).is_err(),
        "a relative path was opened from the filesystem root"
    );

    let root = open_state_directory_path("/").expect("open /");
    assert!(has_cloexec(&root), "the / descriptor lacks FD_CLOEXEC");
    let opened = open_state_directory_path(&base).expect("open base");
    assert!(
        has_cloexec(&opened),
        "the opened descriptor lacks FD_CLOEXEC"
    );
    assert!(directory_still_matches(&base, &opened));
}

#[test]
fn open_state_directory_at_opens_only_a_real_directory_with_close_on_exec() {
    let (_base, base) = temp_base();
    let directory = make_directory(&profile::join(&base, "directory"), 0o700);
    make_file(&profile::join(&base, "file"), 0o600);
    symlink(&directory, &profile::join(&base, "link"));
    let parent = open_state_directory_path(&base).expect("open base");

    let opened = open_state_directory_at(parent.as_fd(), "directory").expect("open directory");
    assert!(
        has_cloexec(&opened),
        "open_state_directory_at lacks FD_CLOEXEC"
    );
    assert!(directory_still_matches(&directory, &opened));
    let raw = open_state_directory_at_raw(parent.as_fd(), "directory").expect("open directory raw");
    assert!(
        has_cloexec(&raw),
        "open_state_directory_at_raw lacks FD_CLOEXEC"
    );
    assert!(directory_still_matches(&directory, &raw));

    assert_eq!(
        open_state_directory_at(parent.as_fd(), "file").err(),
        Some(Error::Create)
    );
    assert_eq!(
        open_state_directory_at(parent.as_fd(), "link").err(),
        Some(Error::Create)
    );
    assert_eq!(
        open_state_directory_at_raw(parent.as_fd(), "file").err(),
        Some(Errno::ENOTDIR)
    );
    let link = open_state_directory_at_raw(parent.as_fd(), "link").err();
    assert!(
        matches!(link, Some(Errno::ELOOP) | Some(Errno::ENOTDIR)),
        "a symlink was not refused: {link:?}"
    );
    assert_eq!(
        open_state_directory_at_raw(parent.as_fd(), "..").err(),
        Some(Errno::EINVAL)
    );
}

/// Renames the created entry at `path` aside and puts a fresh owner-only
/// directory in its place, returning the aside path.
fn substitute_directory(path: &str) -> String {
    let aside = format!("{path}.created");
    std::fs::rename(path, &aside).expect("move created entry aside");
    make_directory(path, 0o700);
    aside
}

/// A root replaced by a look-alike directory between `mkdirat` and the open is
/// rejected by the identity recorded at creation, and the discard removes
/// only the edge it created: the look-alike stays.
#[test]
fn construction_rejects_and_keeps_a_root_replaced_after_creation() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let replaced = Arc::new(Mutex::new(None));
    let recorded = replaced.clone();
    let operations = Operations {
        event: Some(once_on(EventKind::RootCreated, move |event| {
            let aside = substitute_directory(&event.path);
            *recorded.lock().expect("replaced") = Some((event.path.clone(), aside));
        })),
        ..Operations::default()
    };

    let created = create_with_operations(&workspace, &cache, &operations);
    let (root, aside) = replaced
        .lock()
        .expect("replaced")
        .clone()
        .expect("root was replaced");
    assert!(created.is_err(), "a replaced root was accepted");
    assert!(
        std::fs::symlink_metadata(&root).is_ok_and(|info| info.is_dir()),
        "the discard removed a directory construction did not create"
    );
    std::fs::remove_dir(&root).expect("remove look-alike root");
    let _ = std::fs::remove_dir_all(&aside);
    assert_no_leaves(&cache);
}

#[test]
fn construction_rejects_a_child_directory_replaced_after_creation() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let root = Arc::new(Mutex::new(String::new()));
    let recorded = root.clone();
    let operations = Operations {
        event: Some(Arc::new(move |event: &Event| {
            if event.kind == EventKind::DirectoryCreated && event.name == "cache" {
                substitute_directory(&event.path);
                *recorded.lock().expect("root") = profile::dir(&event.path);
            }
        })),
        ..Operations::default()
    };

    let created = create_with_operations(&workspace, &cache, &operations);
    assert!(created.is_err(), "a replaced child directory was accepted");
    let root = root.lock().expect("root").clone();
    assert!(!root.is_empty(), "the cache child was not created");
    let _ = std::fs::remove_dir_all(&root);
}

/// A second link to the profile that exists only while the profile is being
/// validated is still rejected: the link count is checked at creation, not
/// only at the final validation.
#[test]
fn construction_rejects_a_profile_linked_at_creation() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let link = profile::join(&base, "profile-link");
    let hook_link = link.clone();
    let operations = Operations {
        event: Some(Arc::new(move |event: &Event| match event.kind {
            EventKind::ProfileCreated => {
                std::fs::hard_link(&event.path, &hook_link).expect("link profile")
            }
            EventKind::FinalValidation => {
                let _ = std::fs::remove_file(&hook_link);
            }
            _ => {}
        })),
        ..Operations::default()
    };

    let created = create_with_operations(&workspace, &cache, &operations);
    assert!(
        created.is_err(),
        "a profile with a second link at creation was accepted"
    );
    let _ = std::fs::remove_file(&link);
    assert_no_leaves(&cache);
}

#[test]
fn final_construction_rejects_a_profile_with_a_second_link() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let link = profile::join(&base, "profile-link");
    let hook_link = link.clone();
    let operations = Operations {
        event: Some(once_on(EventKind::FinalValidation, move |event| {
            std::fs::hard_link(
                profile::join(&event.path, "profiles/profile.sb"),
                &hook_link,
            )
            .expect("link profile");
        })),
        ..Operations::default()
    };

    let created = create_with_operations(&workspace, &cache, &operations);
    assert!(
        created.is_err(),
        "a profile with a second link was accepted"
    );
    assert!(
        std::fs::symlink_metadata(&link).is_ok(),
        "the injected link was not created"
    );
    let _ = std::fs::remove_file(&link);
    assert_no_leaves(&cache);
}

#[test]
fn construction_entries_match_requires_exactly_the_recorded_children() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let state = create(&workspace, &cache).expect("create state");
    let uid = nix::unistd::Uid::effective().as_raw();
    {
        let inner = state.inner.lock().expect("state mutex");
        let root_file = inner.root_file.as_ref().expect("root descriptor");
        let recorded = state.child_identities.clone();
        assert!(state_construction_entries_match(
            root_file,
            &recorded,
            state.profile_identity,
            uid
        ));

        let mut extra = recorded.clone();
        extra.insert("extra".to_string(), state.root_identity);
        assert!(
            !state_construction_entries_match(root_file, &extra, state.profile_identity, uid),
            "a record with an extra child was accepted"
        );
        assert!(
            !state_construction_entries_match(root_file, &recorded, Identity::default(), uid),
            "an unknown profile identity was accepted"
        );
    }
    state.close().expect("close state");
}

/// Every descriptor construction hands to `close_fd` is the profile file
/// created with `O_CLOEXEC`, so it cannot leak into a concurrently spawned
/// child.
#[test]
fn construction_creates_the_profile_with_close_on_exec() {
    let (_base, base) = temp_base();
    let workspace = make_directory(&profile::join(&base, "workspace"), 0o700);
    let cache = make_directory(&profile::join(&base, "user-cache"), 0o700);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let operations = Operations {
        close_fd: Arc::new(move |fd: OwnedFd| {
            recorded.lock().expect("seen").push(has_cloexec(&fd));
            nix::unistd::close(fd)
        }),
        ..Operations::default()
    };

    let state = create_with_operations(&workspace, &cache, &operations).expect("create state");
    assert_eq!(
        *seen.lock().expect("seen"),
        [true],
        "profile descriptor flags at creation"
    );
    assert_eq!(text(&state.directories.root), state.root_text);
    state.close().expect("close state");
}
