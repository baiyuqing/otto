use super::*;

fn spec(path: &str, args: &[&str], directory: &std::path::Path, env: &[&str]) -> Spec {
    Spec {
        stdin: None,
        path: path.to_string(),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
        directory: directory.to_path_buf(),
        environment: env.iter().map(|entry| (*entry).to_string()).collect(),
    }
}

async fn run(spec: Spec) -> (Outcome, Result<(), Error>, String) {
    let manager = Manager::default();
    let mut stdout = Vec::new();
    let mut stderr = std::io::sink();
    let cancel = CancellationToken::new();
    let (outcome, result) = manager
        .run(
            spec,
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &cancel,
        )
        .await;
    manager.close().expect("close");
    (
        outcome,
        result,
        String::from_utf8_lossy(&stdout).into_owned(),
    )
}

#[test]
fn a_slashed_path_is_used_verbatim_and_a_bare_name_needs_a_request_path() {
    let directory = std::path::Path::new("/");
    assert_eq!(
        resolve_executable(&spec("/bin/echo", &[], directory, &[])),
        Ok(PathBuf::from("/bin/echo"))
    );
    assert_eq!(
        resolve_executable(&spec("./echo", &[], directory, &[])),
        Ok(PathBuf::from("./echo"))
    );
    // Without `PATH` in the request there is nowhere to look: the host's
    // own `PATH` is never consulted.
    assert_eq!(
        resolve_executable(&spec("echo", &[], directory, &["LC_ALL=C"])),
        Err(Error::ChildLaunch)
    );
}

#[test]
fn a_bare_name_resolves_only_through_the_requests_path() {
    let directory = tempfile::tempdir().expect("temp dir");
    let executable = directory.path().join("tool");
    std::fs::write(&executable, "#!/bin/sh\nexit 0\n").expect("write tool");
    std::fs::set_permissions(
        &executable,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("chmod tool");
    std::fs::create_dir(directory.path().join("tool directory")).expect("directory candidate");

    let listed = format!("PATH={}", directory.path().display());
    assert_eq!(
        resolve_executable(&spec("tool", &[], directory.path(), &[&listed])),
        Ok(executable.clone())
    );
    // A relative entry joins against the request's own directory, and an
    // empty entry means that directory too.
    assert_eq!(
        resolve_executable(&spec("tool", &[], directory.path(), &["PATH="])),
        Ok(executable.clone())
    );
    assert_eq!(
        resolve_executable(&spec("tool", &[], directory.path(), &["PATH=."])),
        Ok(executable)
    );
    // A directory named like the executable is skipped, not launched.
    assert_eq!(
        resolve_executable(&spec("tool directory", &[], directory.path(), &["PATH=."])),
        Err(Error::ChildLaunch)
    );
    // A readable but non-executable candidate is skipped.
    let plain = directory.path().join("plain");
    std::fs::write(&plain, "data").expect("write plain");
    std::fs::set_permissions(&plain, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("chmod plain");
    assert_eq!(
        resolve_executable(&spec("plain", &[], directory.path(), &["PATH=."])),
        Err(Error::ChildLaunch)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signalled_child_reports_the_darwin_signal_description() {
    let (outcome, result, _) = run(spec(
        "/bin/sh",
        &["-c", "kill -TERM $$"],
        std::path::Path::new("/"),
        &["PATH=/usr/bin:/bin"],
    ))
    .await;
    result.expect("run");
    assert_eq!(
        outcome,
        Outcome {
            code: -1,
            signaled: true,
            signal: "terminated".to_string(),
        }
    );

    let (outcome, result, _) = run(spec(
        "/bin/sh",
        &["-c", "kill -KILL $$"],
        std::path::Path::new("/"),
        &["PATH=/usr/bin:/bin"],
    ))
    .await;
    result.expect("run");
    assert_eq!(outcome.signal, "killed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_child_sees_only_the_request_environment_argv0_and_a_closed_stdin() {
    let (outcome, result, stdout) = run(spec(
        "/bin/sh",
        &[
            "-c",
            r#"printf '%s|%s|%s|' "$0" "$ONLY" "${HOME-unset}"; cat; printf 'eof'"#,
        ],
        std::path::Path::new("/"),
        &["ONLY=value"],
    ))
    .await;
    result.expect("run");
    assert_eq!(outcome.code, 0);
    assert_eq!(stdout, "/bin/sh|value|unset|eof");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backgrounded_descendant_is_killed_with_the_group() {
    let directory = tempfile::tempdir().expect("temp dir");
    let marker = directory.path().join("marker");
    let script = format!(
        "( sleep 5; printf escaped > '{}' ) >/dev/null 2>&1 & exit 0",
        marker.display()
    );
    let (outcome, result, _) = run(spec(
        "/bin/sh",
        &["-c", &script],
        directory.path(),
        &["PATH=/usr/bin:/bin"],
    ))
    .await;
    result.expect("run");
    assert_eq!(outcome.code, 0);
    // `close` returned, so the group was signalled and observed gone. The
    // descendant never reached its write.
    assert!(!marker.exists(), "backgrounded descendant survived");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_descendant_that_exits_on_term_after_the_reap_ends_the_run_before_the_grace() {
    let directory = tempfile::tempdir().expect("temp dir");
    // The descendant's output does not go to the pipes, so its exit produces
    // no pipe event. It signals readiness and then replaces itself with
    // `sleep` without forking, so no fork can race the `SIGTERM` sent to the
    // group at the reap.
    let command = "sh -c ': > ready; exec sleep 30' >/dev/null 2>&1 & \
         while [ ! -f ready ]; do sleep 0.01; done; exit 0";
    let started = std::time::Instant::now();
    let (outcome, result, _) = run(spec(
        "/bin/sh",
        &["-c", command],
        directory.path(),
        &["PATH=/usr/bin:/bin"],
    ))
    .await;
    let elapsed = started.elapsed();
    result.expect("run");
    assert_eq!(outcome, Outcome::default());
    // Only a probe after the reap observes the group gone. Without one the
    // run ends at the `SIGKILL` deadline at the end of the grace.
    assert!(
        elapsed < Duration::from_secs(2),
        "the run ended after {elapsed:?}; the cancellation grace is {DEFAULT_CANCELLATION_GRACE:?}"
    );
}

/// A shell script that runs `trap`, then creates `ready`, then loops; the
/// TERM disposition is in place once `ready` exists. Signalling earlier
/// races the shell's startup and kills it with the default TERM action.
/// The loop ends after 120 s, so a child leaked by a killed test run exits.
fn trapping_loop(trap: &str, ready: &std::path::Path) -> String {
    format!(
        "trap {trap} TERM; : > '{}'; i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done",
        ready.display()
    )
}

async fn wait_ready(ready: &std::path::Path) {
    for _ in 0..5_000 {
        if ready.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("child did not install its TERM handler");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_allows_a_cooperative_term_exit() {
    let manager = Manager::default();
    let mut stdout = std::io::sink();
    let mut stderr = std::io::sink();
    let directory = tempfile::tempdir().expect("temp dir");
    let ready = directory.path().join("ready");
    let command = trapping_loop("'exit 23'", &ready);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        wait_ready(&ready).await;
        token.cancel();
    });
    let (outcome, result) = manager
        .run(
            spec(
                "/bin/sh",
                &["-c", &command],
                std::path::Path::new("/"),
                &["PATH=/usr/bin:/bin"],
            ),
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &cancel,
        )
        .await;
    assert_eq!(result, Err(Error::Cancelled));
    assert_eq!(outcome.code, 23);
    assert!(!outcome.signaled);
    manager.close().expect("close");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_escalates_an_ignored_term_to_kill() {
    let manager = Manager::default();
    let mut stdout = std::io::sink();
    let mut stderr = std::io::sink();
    let directory = tempfile::tempdir().expect("temp dir");
    let ready = directory.path().join("ready");
    let command = trapping_loop("''", &ready);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        wait_ready(&ready).await;
        token.cancel();
    });
    let (outcome, result) = manager
        .run(
            spec(
                "/bin/sh",
                &["-c", &command],
                std::path::Path::new("/"),
                &["PATH=/usr/bin:/bin"],
            ),
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &cancel,
        )
        .await;
    assert_eq!(result, Err(Error::Cancelled));
    assert!(outcome.signaled);
    assert_eq!(outcome.signal, "killed");
    manager.close().expect("close");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_cancellation_grace_escalates_before_the_default() {
    let directory = tempfile::tempdir().expect("temp dir");
    let ready = directory.path().join("ready");
    let command = trapping_loop("''", &ready);
    let manager = Arc::new(Manager::default());
    let runner = manager.clone();
    let cancel = CancellationToken::new();
    let child_cancel = cancel.clone();
    let run = tokio::spawn(async move {
        let mut stdout = std::io::sink();
        let mut stderr = std::io::sink();
        runner
            .run_with_grace(
                spec(
                    "/bin/sh",
                    &["-c", &command],
                    directory.path(),
                    &["PATH=/usr/bin:/bin"],
                ),
                Streams {
                    stdout: &mut stdout,
                    stderr: &mut stderr,
                },
                &child_cancel,
                Duration::from_millis(50),
            )
            .await
    });

    wait_ready(&ready).await;

    let cancelled_at = std::time::Instant::now();
    cancel.cancel();
    let (outcome, result) = tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .expect("custom grace should kill before the default five seconds")
        .expect("run task");
    assert!(
        cancelled_at.elapsed() >= Duration::from_millis(40),
        "SIGKILL preceded the configured grace"
    );
    assert_eq!(result, Err(Error::Cancelled));
    assert!(outcome.signaled);
    assert_eq!(outcome.signal, "killed");
    manager.close().expect("close");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_close_cooperatively_cleans_up_once() {
    let directory = tempfile::tempdir().expect("temp dir");
    let ready = directory.path().join("ready");
    let command = trapping_loop("'exit 24'", &ready);
    let manager = Arc::new(Manager::default());
    let runner = manager.clone();
    let run = tokio::spawn(async move {
        let mut stdout = std::io::sink();
        let mut stderr = std::io::sink();
        let cancel = CancellationToken::new();
        runner
            .run(
                spec(
                    "/bin/sh",
                    &["-c", &command],
                    std::path::Path::new("/"),
                    &["PATH=/usr/bin:/bin"],
                ),
                Streams {
                    stdout: &mut stdout,
                    stderr: &mut stderr,
                },
                &cancel,
            )
            .await
    });

    wait_ready(&ready).await;
    let first = {
        let manager = manager.clone();
        std::thread::spawn(move || manager.close())
    };
    let second = {
        let manager = manager.clone();
        std::thread::spawn(move || manager.close())
    };
    assert_eq!(first.join().expect("first close"), Ok(()));
    assert_eq!(second.join().expect("second close"), Ok(()));

    let (outcome, result) = run.await.expect("run task");
    result.expect("run result");
    assert_eq!(outcome.code, 24);
    assert!(!outcome.signaled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_returns_after_a_run_future_is_dropped_and_kills_its_group() {
    // A caller may drop the run future while the child still runs, for
    // example when a turn is cancelled by dropping its tool call. `close`
    // must not wait for that run, and the child's group must not survive.
    let directory = tempfile::tempdir().expect("temp dir");
    let ready = directory.path().join("ready");
    let descendant = directory.path().join("descendant");
    let command = format!(
        "sleep 30 & echo $! > '{}'; : > '{}'; i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done",
        descendant.display(),
        ready.display()
    );
    let manager = Arc::new(Manager::default());
    {
        let mut stdout = std::io::sink();
        let mut stderr = std::io::sink();
        let cancel = CancellationToken::new();
        let run = manager.run(
            spec(
                "/bin/sh",
                &["-c", &command],
                std::path::Path::new("/"),
                &["PATH=/usr/bin:/bin"],
            ),
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &cancel,
        );
        tokio::select! {
            _ = run => panic!("the child loops until it is killed"),
            () = wait_ready(&ready) => {}
        }
    }
    let descendant_pid = read_pid(&descendant);
    let _cleanup = KillOnDrop(Some(descendant_pid));

    let (sender, receiver) = std::sync::mpsc::channel();
    let closer = manager.clone();
    std::thread::spawn(move || sender.send(closer.close()));
    let closed = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("close returned after the run future was dropped");
    assert_eq!(closed, Ok(()));

    // The descendant was in the dropped child's group. It is reparented and
    // reaped after `SIGKILL`, so allow the reaper a moment.
    for _ in 0..500 {
        if !process_exists(descendant_pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("descendant {descendant_pid} of the dropped run survived");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_manager_refuses_later_runs() {
    let manager = Manager::default();
    manager.close().expect("close");
    manager.close().expect("second close");
    let mut stdout = std::io::sink();
    let mut stderr = std::io::sink();
    let cancel = CancellationToken::new();
    let (outcome, result) = manager
        .run(
            spec(
                "/bin/sh",
                &["-c", "exit 0"],
                std::path::Path::new("/"),
                &["PATH=/usr/bin:/bin"],
            ),
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &cancel,
        )
        .await;
    assert_eq!((outcome, result), (Outcome::default(), Err(Error::Closed)));
}

/// Sends `SIGKILL` to `pid` when dropped, so a process the test left behind
/// is stopped even when an assertion fails first.
struct KillOnDrop(Option<i32>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = nix::sys::signal::kill(Pid::from_raw(pid), Signal::SIGKILL);
        }
    }
}

fn read_pid(path: &std::path::Path) -> i32 {
    std::fs::read_to_string(path)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid")
}

fn process_exists(pid: i32) -> bool {
    nix::sys::signal::kill(Pid::from_raw(pid), None).is_ok()
}

/// Runs `path args` with a 50 ms grace between `SIGTERM` and `SIGKILL`.
async fn run_with_short_grace(
    path: &str,
    args: &[&str],
    directory: &std::path::Path,
) -> (Outcome, Result<(), Error>) {
    let manager = Manager::default();
    let mut stdout = std::io::sink();
    let mut stderr = std::io::sink();
    let cancel = CancellationToken::new();
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        manager.run_with_grace(
            spec(path, args, directory, &["PATH=/usr/bin:/bin"]),
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &cancel,
            Duration::from_millis(50),
        ),
    )
    .await
    .expect("run settles");
    manager.close().expect("close");
    result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_descendant_that_ignores_term_is_killed_after_the_leader_exits() {
    let directory = tempfile::tempdir().expect("temp dir");
    // The descendant ignores TERM, publishes its pid once the disposition is
    // in place, and loops. The leader exits as soon as the pid is published.
    let command = "sh -c 'trap \"\" TERM; echo $$ > pid.tmp; mv pid.tmp pid; \
         i=0; while [ $i -lt 120 ]; do sleep 1; i=$((i+1)); done' >/dev/null 2>&1 & \
         while [ ! -f pid ]; do sleep 0.01; done; exit 0";
    let (outcome, result) =
        run_with_short_grace("/bin/sh", &["-c", command], directory.path()).await;
    let descendant = read_pid(&directory.path().join("pid"));
    let _guard = KillOnDrop(Some(descendant));
    let alive = process_exists(descendant);
    assert_eq!(result, Ok(()));
    assert_eq!(outcome, Outcome::default());
    assert!(
        !alive,
        "the TERM-ignoring descendant survived its group cleanup"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_group_that_outlives_kill_reports_a_termination_failure() {
    let directory = tempfile::tempdir().expect("temp dir");
    // A helper leaves the leader's group and forks a member that joins the
    // leader's group. The helper never reaps the member, so once a signal
    // kills it the group keeps a zombie that no signal removes while the
    // helper lives.
    let script = r#"
        my $group = getpgrp();
        defined(my $helper = fork()) or die;
        if ($helper == 0) {
            open(STDOUT, '>', '/dev/null'); open(STDERR, '>', '/dev/null');
            setpgrp(0, 0);
            defined(my $member = fork()) or die;
            if ($member == 0) { setpgrp(0, $group); sleep 60; exit 0; }
            select(undef, undef, undef, 0.01) until getpgrp($member) == $group;
            open(my $out, '>', 'helper.tmp'); print $out "$$\n"; close($out);
            rename('helper.tmp', 'helper');
            sleep 60;
            exit 0;
        }
        select(undef, undef, undef, 0.01) until -e 'helper';
        exit 0;
    "#;
    let (outcome, result) =
        run_with_short_grace("/usr/bin/perl", &["-e", script], directory.path()).await;
    let helper = read_pid(&directory.path().join("helper"));
    let _guard = KillOnDrop(Some(helper));
    assert_eq!(outcome, Outcome::default());
    assert_eq!(result, Err(Error::ChildTerminate));
}

/// The drain loop is the only waiter on `cleanup_changed` and calls
/// `advance_cleanup` itself at the top of every iteration. A notification from
/// that call would leave a stored permit, so the next `select!` would return at
/// once and the loop would spin instead of sleeping until the cleanup wake.
#[tokio::test]
async fn advancing_cleanup_stores_no_wakeup_for_the_drain_loop() {
    use std::os::unix::process::CommandExt;

    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "trap '' TERM; exec /bin/sleep 30"])
        .process_group(0)
        .spawn()
        .expect("spawn");
    let pid = child.id() as i32;
    let entry = Entry {
        pid,
        cancellation_grace: Duration::from_secs(30),
        termination: Mutex::new(Termination::default()),
        cleanup_changed: tokio::sync::Notify::new(),
        _fence_registration: otto_process::child_fence::Children::register(
            otto_process::child_fence::Children::global(),
            pid,
            true,
        ),
    };
    let window = Duration::from_millis(100);

    // A trigger from outside the loop (close) must still wake it.
    entry.begin_cleanup(CleanupTrigger::Close);
    assert!(
        tokio::time::timeout(window, entry.cleanup_changed.notified())
            .await
            .is_ok(),
        "begin_cleanup must wake the drain loop"
    );

    entry.advance_cleanup();
    let woke = tokio::time::timeout(window, entry.cleanup_changed.notified())
        .await
        .is_ok();

    let _ = nix::sys::signal::kill(Pid::from_raw(-pid), Signal::SIGKILL);
    let _ = child.wait();
    assert!(!woke, "advance_cleanup must not leave a wakeup permit");
}

/// A completed leader with its group still answering the probe and five
/// seconds left before `SIGKILL`.
fn reaped_with_group_present(reaped_at: Instant) -> Termination {
    Termination {
        trigger: Some(CleanupTrigger::Completion),
        term_deadline: Some(reaped_at + DEFAULT_CANCELLATION_GRACE),
        leader_reaped_at: Some(reaped_at),
        ..Termination::default()
    }
}

#[test]
fn a_reaped_group_that_still_answers_is_probed_again_within_the_maximum_interval() {
    let reaped_at = Instant::now();
    let state = reaped_with_group_present(reaped_at);
    assert_eq!(
        state.cleanup_wake(reaped_at),
        Some(reaped_at + GROUP_OBSERVATION_INTERVAL),
        "the first probe after the reap is one observation interval away"
    );
    // The wait equals the time since the reap, so on-time probes come at
    // about 1, 2, 4, ... ms, and the wait stops growing at the maximum.
    let ms = Duration::from_millis;
    for (since_reap, wait) in [
        (Duration::from_micros(300), ms(1)),
        (ms(2), ms(2)),
        (ms(16), ms(16)),
        (ms(50), ms(50)),
        (ms(51), ms(50)),
        (Duration::from_secs(4), ms(50)),
    ] {
        let now = reaped_at + since_reap;
        assert_eq!(
            state.cleanup_wake(now),
            Some(now + wait),
            "{since_reap:?} after the reap"
        );
    }
    // Over the whole grace the wake is never more than the maximum interval
    // away and never after the `SIGKILL` deadline.
    let deadline = reaped_at + DEFAULT_CANCELLATION_GRACE;
    for elapsed in (0..=5_000).map(ms) {
        let now = reaped_at + elapsed;
        let wake = state.cleanup_wake(now).expect("a cleanup step is pending");
        assert!(
            wake <= now + GROUP_RECHECK_MAX_INTERVAL,
            "{elapsed:?} after the reap"
        );
        assert!(wake <= deadline, "{elapsed:?} after the reap");
    }
    let near_deadline = deadline - ms(10);
    assert_eq!(state.cleanup_wake(near_deadline), Some(deadline));
}

#[test]
fn after_sigkill_the_group_is_polled_every_observation_interval() {
    let reaped_at = Instant::now();
    let now = reaped_at + DEFAULT_CANCELLATION_GRACE;
    let killed = Termination {
        kill_sent: true,
        observation_deadline: Some(now + GROUP_OBSERVATION_DEADLINE),
        ..reaped_with_group_present(reaped_at)
    };
    assert_eq!(
        killed.cleanup_wake(now),
        Some(now + GROUP_OBSERVATION_INTERVAL)
    );
    let killed_before_the_reap = Termination {
        trigger: Some(CleanupTrigger::Cancellation),
        term_deadline: Some(now),
        kill_sent: true,
        observation_deadline: Some(now + GROUP_OBSERVATION_DEADLINE),
        ..Termination::default()
    };
    assert_eq!(
        killed_before_the_reap.cleanup_wake(now),
        Some(now + GROUP_OBSERVATION_INTERVAL)
    );
}

#[test]
fn before_the_reap_the_next_cleanup_step_is_sigkill_at_the_deadline() {
    let now = Instant::now();
    let deadline = now + DEFAULT_CANCELLATION_GRACE;
    let cancelling = Termination {
        trigger: Some(CleanupTrigger::Cancellation),
        term_deadline: Some(deadline),
        ..Termination::default()
    };
    assert_eq!(cancelling.cleanup_wake(now), Some(deadline));
}

#[test]
fn no_cleanup_step_is_pending_when_settled_or_untriggered() {
    let now = Instant::now();
    assert_eq!(Termination::default().cleanup_wake(now), None);
    let settled = Termination {
        group_gone: true,
        settled: true,
        ..reaped_with_group_present(now)
    };
    assert_eq!(settled.cleanup_wake(now), None);
}

/// Darwin answers `EPERM` to `kill(-pgid, 0)` for a short time after the
/// leader is reaped, even when no member is left. The seam reproduces that
/// window. The drain loop must probe again soon instead of sleeping until the
/// `SIGKILL` deadline at the end of the default 5 s grace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_child_is_not_held_for_the_grace_by_eperm_after_the_reap() {
    let window = Duration::from_millis(50);
    let manager = Manager {
        simulated_eperm_after_reap: Some(window),
        ..Manager::default()
    };
    let mut stdout = std::io::sink();
    let mut stderr = std::io::sink();
    let cancel = CancellationToken::new();
    let started = std::time::Instant::now();
    let (outcome, result) = tokio::time::timeout(
        Duration::from_secs(30),
        manager.run(
            spec(
                "/bin/sh",
                &["-c", "exit 0"],
                std::path::Path::new("/"),
                &["PATH=/usr/bin:/bin"],
            ),
            Streams {
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
            &cancel,
        ),
    )
    .await
    .expect("run settles");
    let elapsed = started.elapsed();
    manager.close().expect("close");
    assert_eq!(result, Ok(()));
    assert_eq!(outcome, Outcome::default());
    // The group cannot be observed gone while the simulated window is open,
    // so a shorter run means the seam was not in effect.
    assert!(elapsed >= window, "the run ended after {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(1),
        "the run ended after {elapsed:?}; the cancellation grace is {DEFAULT_CANCELLATION_GRACE:?}"
    );
}
