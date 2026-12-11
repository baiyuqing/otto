//! The startup self-test and its probes.

use super::*;
use crate::sandbox::WriteScope;

impl SeatbeltDriver {
    /// Proves the base profile allows what it promises and denies what it
    /// forbids; see [`SeatbeltDriver::run_self_test`].
    pub(super) async fn run_startup_self_test(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        self.run_self_test(&self.profile_path, &WriteScope::Workspace, cancel)
            .await
    }

    /// Runs the self-test probes under the profile at `profile`, rendered for
    /// `scope`.
    ///
    /// The probes run under the real profile: the profile loads at all, a file
    /// under the private temp directory reads back, the writable fixtures
    /// accept a write through a descriptor they re-identify by device, inode,
    /// type, owner, permissions and link count, and a file under the profile
    /// directory is refused for both reading and writing. A fixture at the
    /// workspace root is among the writable fixtures when `scope` permits its
    /// name; otherwise a write to it must be refused and leave it unchanged.
    pub(super) async fn run_self_test(
        &self,
        profile: &str,
        scope: &WriteScope,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        const ALLOWED_READ: &str = "otto-seatbelt-allowed-read";
        const ALLOWED_WRITE: &str = "otto-seatbelt-allowed-write";
        const DENIED: &str = "otto-seatbelt-denied-fixture";

        let deadline = cancel.child_token();
        let timer = {
            let token = deadline.clone();
            tokio::spawn(async move {
                tokio::time::sleep(SELF_TEST_TIMEOUT).await;
                token.cancel();
            })
        };
        let temp_path = self.state.directories.temp.to_string_lossy().into_owned();
        let mut fixtures = selftest::Fixtures::prepare(
            &self.workspace,
            &temp_path,
            &self.state.profiles,
            ALLOWED_READ,
            DENIED,
        )
        .map_err(|_| Error::unavailable(UnavailableReason::SelfTestFailed))?;

        let probes = Probes {
            profile,
            scope,
            caller: cancel,
            deadline: &deadline,
            allowed_read: ALLOWED_READ,
            allowed_write: ALLOWED_WRITE,
            denied: DENIED,
        };
        let probes = self.self_test_probes(&fixtures, &probes).await;
        let cleanup = fixtures.cleanup();
        timer.abort();
        if probes.is_err() || cleanup.is_err() {
            return probes.and(Err(Error::unavailable(UnavailableReason::SelfTestFailed)));
        }
        Ok(())
    }

    async fn self_test_probes(
        &self,
        fixtures: &selftest::Fixtures,
        probes: &Probes<'_>,
    ) -> Result<(), Error> {
        let unavailable = || Error::unavailable(UnavailableReason::SelfTestFailed);
        let read_fixture = fixtures
            .get(selftest::Kind::AllowedRead)
            .map_err(|_| unavailable())?;
        let denied_read = fixtures
            .get(selftest::Kind::DeniedRead)
            .map_err(|_| unavailable())?;
        let denied_write = fixtures
            .get(selftest::Kind::DeniedWrite)
            .map_err(|_| unavailable())?;
        let workspace_fixture = fixtures
            .get(selftest::Kind::WorkspaceWrite)
            .map_err(|_| unavailable())?;
        let writable: &[selftest::Kind] = if probes.scope.permits(workspace_fixture.name()) {
            &[
                selftest::Kind::WorkspaceWrite,
                selftest::Kind::AllowedPrivateWrite,
            ]
        } else {
            &[selftest::Kind::AllowedPrivateWrite]
        };

        let (outcome, stdout) = self
            .run_probe(probes, &["/bin/sh", "-c", "exit 0"], None)
            .await?;
        if !successful(&outcome) || !stdout.is_empty() {
            return Err(unavailable());
        }

        let (outcome, stdout) = self
            .run_probe(probes, &["/bin/cat", read_fixture.path()], None)
            .await?;
        if !successful(&outcome)
            || stdout != probes.allowed_read.as_bytes()
            || read_fixture.validate_contents(probes.allowed_read).is_err()
        {
            return Err(unavailable());
        }

        let arguments = fixtures
            .write_probe_arguments(writable)
            .map_err(|_| unavailable())?;
        let mut write_probe: Vec<&str> = vec![
            "/usr/bin/perl",
            "-MFcntl=O_WRONLY,O_NOFOLLOW",
            "-e",
            WRITE_PROBE_SCRIPT,
            probes.allowed_write,
        ];
        write_probe.extend(arguments.iter().map(String::as_str));
        let (outcome, stdout) = self
            .run_probe(probes, &write_probe, Some((fixtures, writable)))
            .await?;
        if !successful(&outcome) || !stdout.is_empty() {
            return Err(unavailable());
        }
        if fixtures
            .validate_written_contents(writable, probes.allowed_write)
            .is_err()
        {
            return Err(unavailable());
        }

        let (outcome, stdout) = self
            .run_probe(probes, &["/bin/cat", denied_read.path()], None)
            .await?;
        if !denied_result(&outcome)
            || !stdout.is_empty()
            || denied_read.validate_contents(probes.denied).is_err()
        {
            return Err(unavailable());
        }

        let mut refused = vec![(denied_write, probes.denied)];
        if !writable.contains(&selftest::Kind::WorkspaceWrite) {
            refused.push((workspace_fixture, ""));
        }
        for (fixture, contents) in refused {
            let (outcome, stdout) = self
                .run_probe(
                    probes,
                    &[
                        "/bin/sh",
                        "-c",
                        r#"printf changed > "$1""#,
                        "probe",
                        fixture.path(),
                    ],
                    None,
                )
                .await?;
            if !denied_result(&outcome)
                || !stdout.is_empty()
                || fixture.validate_contents(contents).is_err()
            {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    /// Runs one probe under the real profile with a fixed, minimal environment.
    ///
    /// `revalidate` is re-checked immediately before dispatch, closing the
    /// window between building the probe's arguments and the child starting.
    async fn run_probe(
        &self,
        probes: &Probes<'_>,
        argv: &[&str],
        revalidate: Option<(&selftest::Fixtures, &[selftest::Kind])>,
    ) -> Result<(Outcome, Vec<u8>), Error> {
        let unavailable = || Error::unavailable(UnavailableReason::SelfTestFailed);
        let (caller, deadline) = (probes.caller, probes.deadline);
        check_cancelled(caller)?;
        check_cancelled(deadline)?;

        let mut stdout = BoundedCollector::new(SELF_TEST_OUTPUT_LIMIT);
        let mut ordinary = BoundedCollector::new(SELF_TEST_OUTPUT_LIMIT);
        let mut stderr = StderrFilter::new(&mut ordinary, None);

        let temp_path = self.state.directories.temp.to_string_lossy().into_owned();
        let spec = Spec {
            stdin: None,
            path: SANDBOX_EXEC_PATH.to_string(),
            args: sandbox_exec_args(
                probes.profile,
                argv.iter().map(|value| (*value).to_string()),
            ),
            directory: std::path::PathBuf::from(&self.workspace),
            environment: vec![
                "PATH=/usr/bin:/bin".to_string(),
                format!("TMPDIR={temp_path}"),
                "LC_ALL=C".to_string(),
            ],
        };
        if let Some((fixtures, kinds)) = revalidate {
            fixtures
                .validate_before_write_dispatch(kinds)
                .map_err(|_| unavailable())?;
            check_cancelled(caller)?;
            check_cancelled(deadline)?;
        }

        let (outcome, result) = self
            .processes
            .run(
                spec,
                Streams {
                    stdout: &mut stdout,
                    stderr: &mut stderr,
                },
                deadline,
            )
            .await;
        let finish = stderr.finish();
        let infrastructure = stderr.infrastructure_failure();
        if result.is_err()
            || finish.is_err()
            || infrastructure
            || stdout.overflowed()
            || ordinary.overflowed()
        {
            return Err(unavailable());
        }
        Ok((outcome, stdout.into_bytes()))
    }
}

/// What one self-test run checks and under which profile.
struct Probes<'a> {
    profile: &'a str,
    scope: &'a WriteScope,
    caller: &'a CancellationToken,
    deadline: &'a CancellationToken,
    allowed_read: &'a str,
    allowed_write: &'a str,
    denied: &'a str,
}
