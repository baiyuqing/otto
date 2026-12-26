//! The `Driver` trait implementation: execution, grace handling and close.

use super::*;

#[async_trait]
impl Driver for SeatbeltDriver {
    fn id(&self) -> DriverId {
        DriverId::new(super::super::ID)
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            read_confinement: true,
            write_confinement: true,
            unix_socket_deny: true,
            network_allow: self.network() == Some(NetworkMode::Allow),
            network_deny: self.network() == Some(NetworkMode::Deny),
            network_filtered: self.network() == Some(NetworkMode::Filtered),
            scoped_writes: true,
        }
    }

    async fn execute(
        &self,
        request: Request,
        streams: Streams<'_>,
        cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), Error>) {
        self.execute_with_grace(request, streams, cancel, DEFAULT_CANCELLATION_GRACE)
            .await
    }

    async fn execute_with_grace(
        &self,
        mut request: Request,
        streams: Streams<'_>,
        cancel: &CancellationToken,
        cancellation_grace: Duration,
    ) -> (ExitStatus, Result<(), Error>) {
        if !self.valid_request(&request) {
            return (ExitStatus::default(), Err(Error::InvalidRequest));
        }
        if let Err(error) = check_cancelled(cancel) {
            return (ExitStatus::default(), Err(error));
        }
        {
            let inner = self.inner.lock().expect("seatbelt driver state");
            if inner.closed {
                return (ExitStatus::default(), Err(Error::Closed));
            }
            if inner.poisoned {
                return (
                    ExitStatus::default(),
                    Err(Error::unavailable(UnavailableReason::RuntimeFailure)),
                );
            }
        }
        if let Err(error) = check_cancelled(cancel) {
            return (ExitStatus::default(), Err(error));
        }
        let profile = match self.profile_for(&request.write_scope, cancel).await {
            Ok(profile) => profile,
            Err(error) => return (ExitStatus::default(), Err(error)),
        };

        let Some(tag) = violations::invocation_tag(&self.private_directories().root) else {
            return (
                ExitStatus::default(),
                Err(Error::unavailable(UnavailableReason::RuntimeFailure)),
            );
        };
        let proxy = match self.prepare_network(&mut request).await {
            Ok(proxy) => proxy,
            Err(error) => return (ExitStatus::default(), Err(error)),
        };
        let report_denials = request.report_denials;
        let mut args = vec!["-D".to_owned(), format!("OTTO_TAG={tag}")];
        if let Some(proxy) = &proxy {
            args.extend([
                "-D".to_owned(),
                format!("OTTO_PROXY=localhost:{}", proxy.port()),
            ]);
        }
        args.extend(sandbox_exec_args(&profile, request.argv.into_iter()));
        let spec = Spec {
            stdin: request.stdin,
            path: SANDBOX_EXEC_PATH.to_string(),
            args,
            directory: request.dir,
            environment: request.env,
        };
        let (outcome, result, output_failure) = {
            let mut scrub = super::scrub::Scrub::new(proxy.as_ref(), streams);
            let streams = scrub.streams();
            let latch = || self.poison();
            let mut stderr = StderrFilter::new(streams.stderr, Some(&latch));
            let (outcome, result) = self
                .processes
                .run_with_grace(
                    spec,
                    Streams {
                        stdout: streams.stdout,
                        stderr: &mut stderr,
                    },
                    cancel,
                    cancellation_grace,
                )
                .await;
            let finish = stderr.finish();
            let filter_failure = stderr.infrastructure_failure();
            drop(stderr);
            let scrub_finish = scrub.finish();
            (
                outcome,
                result,
                filter_failure || finish.is_err() || scrub_finish.is_err(),
            )
        };
        let report_denials =
            report_denials && result.is_ok() && (outcome.code != 0 || outcome.signaled);
        let mut denials = if report_denials {
            proxy
                .as_ref()
                .map_or_else(Vec::new, |proxy| proxy.denials())
        } else {
            Vec::new()
        };
        let proxy_failure_codes = proxy
            .as_ref()
            .map_or_else(Vec::new, |proxy| proxy.failure_codes());
        drop(proxy);

        let infrastructure =
            output_failure || matches!(&result, Err(error) if infrastructure_error(error));
        if infrastructure {
            self.poison();
        }
        let mut status = ExitStatus {
            code: outcome.code,
            signaled: outcome.signaled,
            signal: outcome.signal,
            proxy_failure_codes,
            ..Default::default()
        };
        if check_cancelled(cancel).is_err() {
            return (status, Err(Error::Cancelled));
        }
        if infrastructure {
            return (
                ExitStatus {
                    proxy_failure_codes: status.proxy_failure_codes,
                    ..Default::default()
                },
                Err(Error::unavailable(UnavailableReason::RuntimeFailure)),
            );
        }
        if report_denials {
            if let Some(monitor) = self.monitor.as_ref().filter(|monitor| monitor.running()) {
                // Log delivery lags the denied syscall.
                tokio::time::sleep(DENIAL_DELIVERY_WAIT).await;
                denials.extend(monitor.for_invocation(&tag));
            }
            (status.denials, status.denials_omitted) = violations::summarize(denials);
        }
        (status, bounded_execution_error(result))
    }

    fn close(&self) -> Result<(), Error> {
        let mut inner = self.inner.lock().expect("seatbelt driver state");
        if inner.closed {
            while !inner.close_done {
                inner = self.progress.wait(inner).expect("seatbelt driver state");
            }
            return inner.close_result.clone().unwrap_or(Ok(()));
        }
        inner.closed = true;
        drop(inner);

        self.close_monitor();
        let manager = self.processes.close();
        let cleanup = self.state.close();
        let result = match (manager, cleanup) {
            (Err(error), _) => Err(error),
            (Ok(()), Err(_)) => Err(Error::unavailable(UnavailableReason::RuntimeFailure)),
            (Ok(()), Ok(())) => Ok(()),
        };

        let mut inner = self.inner.lock().expect("seatbelt driver state");
        inner.close_result = Some(result.clone());
        inner.close_done = true;
        drop(inner);
        self.progress.notify_all();
        result
    }
}
