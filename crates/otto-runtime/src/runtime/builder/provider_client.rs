//! Provider client dispatch, request timeouts and observed calls.

use super::*;

#[async_trait::async_trait]
impl Provider for ProviderClient {
    fn capabilities(&self) -> otto_core::provider::ProviderCapabilities {
        match self {
            Self::Compat { client, .. } => client.capabilities(),
            Self::Claude { client, .. } => client.capabilities(),
            Self::ChatGpt { client, .. } => client.capabilities(),
            Self::Unavailable => otto_core::provider::ProviderCapabilities::default(),
            #[cfg(any(test, feature = "test-support"))]
            Self::Scripted(provider) => provider.capabilities(),
        }
    }

    async fn complete(
        &self,
        request: &Request,
        emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        self.complete_observed(request, emit, control, &otto_core::diagnostics::Noop)
            .await
    }

    fn complete_observed<'a>(
        &'a self,
        request: &'a Request,
        emit: StreamSink<'a>,
        control: &'a dyn OperationControl,
        observer: &'a dyn otto_core::diagnostics::Observer,
    ) -> otto_core::provider::DiagnosticFuture<'a> {
        Box::pin(async move {
            match self {
                Self::Compat {
                    client,
                    timeout,
                    cancellation_grace,
                } => {
                    complete_with_timeout(
                        &ObservedProvider {
                            inner: client.as_ref(),
                            observer,
                        },
                        request,
                        emit,
                        control,
                        *timeout,
                        *cancellation_grace,
                    )
                    .await
                }
                Self::Claude {
                    client,
                    timeout,
                    cancellation_grace,
                } => {
                    complete_with_timeout(
                        &ObservedProvider {
                            inner: client.as_ref(),
                            observer,
                        },
                        request,
                        emit,
                        control,
                        *timeout,
                        *cancellation_grace,
                    )
                    .await
                }
                Self::ChatGpt {
                    client,
                    timeout,
                    cancellation_grace,
                } => {
                    complete_with_timeout(
                        &ObservedProvider {
                            inner: client.as_ref(),
                            observer,
                        },
                        request,
                        emit,
                        control,
                        *timeout,
                        *cancellation_grace,
                    )
                    .await
                }
                Self::Unavailable => ProviderSettlement::failed(
                    ProviderError::Other(
                        "provider is unavailable: redaction is incomplete".to_string(),
                    ),
                    0,
                    otto_core::model::EffectCertainty::NotStarted,
                ),
                #[cfg(any(test, feature = "test-support"))]
                Self::Scripted(provider) => {
                    provider
                        .complete_observed(request, emit, control, observer)
                        .await
                }
            }
        })
    }
}

struct ObservedProvider<'a, P: ?Sized> {
    inner: &'a P,
    observer: &'a dyn otto_core::diagnostics::Observer,
}
#[async_trait::async_trait]
impl<P: Provider + Sync + ?Sized> Provider for ObservedProvider<'_, P> {
    fn capabilities(&self) -> otto_core::provider::ProviderCapabilities {
        self.inner.capabilities()
    }
    async fn complete(
        &self,
        request: &Request,
        emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        self.inner
            .complete_observed(request, emit, control, self.observer)
            .await
    }
}

pub(super) fn provider_stop_settlement(reason: OperationStopReason) -> ProviderSettlement {
    ProviderSettlement::stopped(
        if reason == OperationStopReason::Deadline {
            ProviderError::DeadlineExceeded
        } else {
            ProviderError::Cancelled
        },
        0,
        otto_core::model::EffectCertainty::NotStarted,
        reason,
    )
}

pub(super) async fn complete_with_timeout<P: Provider + ?Sized>(
    provider: &P,
    request: &Request,
    emit: StreamSink<'_>,
    parent: &dyn OperationControl,
    timeout: Option<Duration>,
    cancellation_grace: Duration,
) -> ProviderSettlement {
    if let Some(reason) = parent.admission_stop_reason() {
        return provider_stop_settlement(reason);
    }
    let control = Control::new(Deadline::child(parent.remaining(), timeout));
    let mut complete = std::pin::pin!(provider.complete(request, emit, &control));
    let deadline = control.deadline();
    let reason = tokio::select! {
        biased;
        result = &mut complete => return result,
        () = parent.cancellation_token().cancelled() => {
            let reason = parent
                .stop_reason()
                .unwrap_or(OperationStopReason::UserCancellation);
            control.stop(reason);
            reason
        }
        () = deadline.expired() => {
            control.stop(OperationStopReason::Deadline);
            OperationStopReason::Deadline
        }
    };
    match tokio::time::timeout(cancellation_grace, &mut complete).await {
        Ok(settlement) => settlement,
        Err(_) => ProviderSettlement::stopped(
            if reason == OperationStopReason::Deadline {
                ProviderError::DeadlineExceeded
            } else {
                ProviderError::Cancelled
            },
            1,
            otto_core::model::EffectCertainty::Unknown,
            reason,
        ),
    }
}

pub(super) async fn drive_with_control<F, T>(
    future: F,
    parent_cancel: &CancellationToken,
    control: &Control,
) -> T
where
    F: Future<Output = T>,
{
    let mut future = std::pin::pin!(future);
    let deadline = control.deadline();
    tokio::select! {
        biased;
        result = &mut future => result,
        () = parent_cancel.cancelled() => {
            control.stop(OperationStopReason::UserCancellation);
            future.await
        }
        () = deadline.expired() => {
            control.stop(OperationStopReason::Deadline);
            future.await
        }
    }
}

impl ProviderClient {
    /// The provider behind the client: `None` when the redaction boundary is
    /// closed and no client exists.
    pub(crate) fn provider(&self) -> Option<Arc<dyn Provider + Send + Sync>> {
        match self {
            Self::Compat { client, .. } => Some(Arc::clone(client) as _),
            Self::Claude { client, .. } => Some(Arc::clone(client) as _),
            Self::ChatGpt { client, .. } => Some(Arc::clone(client) as _),
            Self::Unavailable => None,
            #[cfg(any(test, feature = "test-support"))]
            Self::Scripted(provider) => Some(Arc::clone(provider)),
        }
    }

    /// The request sizer of a real client; scripted and unavailable clients
    /// have none.
    pub(crate) fn request_sizer(&self) -> Option<Arc<dyn RequestSizer + Send + Sync>> {
        match self {
            Self::Compat { client, .. } => Some(Arc::clone(client) as _),
            Self::Claude { client, .. } => Some(Arc::clone(client) as _),
            Self::ChatGpt { client, .. } => Some(Arc::clone(client) as _),
            Self::Unavailable => None,
            #[cfg(any(test, feature = "test-support"))]
            Self::Scripted(_) => None,
        }
    }

    /// The `list_models` tool for a real client's catalog.
    pub(crate) fn list_models_tool(
        &self,
        max_output: usize,
    ) -> Option<Box<dyn Tool + Send + Sync>> {
        Some(match self {
            Self::Compat { client, .. } => {
                Box::new(models::ListModelsTool::new(Arc::clone(client), max_output))
            }
            Self::Claude { client, .. } => Box::new(models::ListModelsTool::claude(
                Arc::clone(client),
                max_output,
            )),
            Self::ChatGpt { client, .. } => Box::new(models::ListModelsTool::chatgpt(
                Arc::clone(client),
                max_output,
            )),
            Self::Unavailable => return None,
            #[cfg(any(test, feature = "test-support"))]
            Self::Scripted(_) => return None,
        })
    }
}

impl Builder {
    /// The provider client and the secret redactor the normal agents use for `runtime`. The
    /// development evaluation (`otto eval memory-retraction`) calls its provider only through an
    /// `Agent` built with this redactor.
    pub fn eval_provider_access(
        &self,
        runtime: &Runtime,
    ) -> Result<(ProviderClient, Redactor), BuildError> {
        let redactor = self.boundary_redactor(Some(runtime));
        let client = self.provider_client(runtime, redactor.allows_dynamic_content())?;
        Ok((client, redactor))
    }
}

impl Builder {
    /// The provider client for `runtime`; `Unavailable` unless `dynamic`, the
    /// result of `boundary_allows_dynamic(Some(runtime))`, is true.
    pub(super) fn provider_client(
        &self,
        runtime: &Runtime,
        dynamic: bool,
    ) -> Result<ProviderClient, BuildError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some((_, provider)) = TEST_PROVIDERS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(home, _)| *home == self.home)
        {
            return Ok(ProviderClient::Scripted(provider.clone()));
        }
        Ok(if !dynamic {
            ProviderClient::Unavailable
        } else if runtime.provider_type == otto_core::config::PROVIDER_CLAUDE {
            ProviderClient::Claude {
                client: {
                    let client = crate::provider::claude::Client::new_trusted(
                        runtime
                            .endpoint
                            .as_ref()
                            .ok_or_else(|| "missing trusted provider endpoint".to_string())?,
                        &runtime.api_key,
                        &runtime.api_version,
                        &runtime.workspace_id,
                    );
                    Arc::new(match missing_credential_message(runtime) {
                        Some(message) => client.with_missing_credential(&message),
                        None => client,
                    })
                },
                timeout: runtime.resilience.deadlines.provider_timeout,
                cancellation_grace: runtime.resilience.deadlines.cancellation_grace,
            }
        } else if runtime.provider_type == otto_core::config::PROVIDER_CHATGPT {
            ProviderClient::ChatGpt {
                client: Arc::new(
                    chatgpt_client(
                        &self.auth_path,
                        &self.auth_credentials,
                        self.auth_credentials_loaded,
                    )?
                    .with_catalog_cache(
                        std::path::Path::new(&self.home).join(".otto/cache/chatgpt-models.json"),
                    )
                    .with_hosted_web_search(self.hosted_search(Some(runtime))),
                ),
                timeout: runtime.resilience.deadlines.provider_timeout,
                cancellation_grace: runtime.resilience.deadlines.cancellation_grace,
            }
        } else {
            ProviderClient::Compat {
                client: {
                    let client = Client::new_trusted(
                        runtime
                            .endpoint
                            .as_ref()
                            .ok_or_else(|| "missing trusted provider endpoint".to_string())?,
                        &runtime.api_key,
                    );
                    Arc::new(match missing_credential_message(runtime) {
                        Some(message) => client.with_missing_credential(&message),
                        None => client,
                    })
                },
                timeout: runtime.resilience.deadlines.provider_timeout,
                cancellation_grace: runtime.resilience.deadlines.cancellation_grace,
            }
        })
    }
}

/// The request-time error for a provider with no API key bound, naming only the
/// variable (never a value) and both recovery paths.
pub(crate) fn missing_credential_message(runtime: &Runtime) -> Option<String> {
    if !runtime.api_key.is_empty() {
        return None;
    }
    let variable = if runtime.api_key_env.is_empty() {
        otto_core::config::providers::FALLBACK_API_KEY_ENV
    } else {
        runtime.api_key_env.as_str()
    };
    Some(format!(
        "missing api key for provider \"{}\": set {variable} and restart Otto, or switch to a model whose provider has credentials (for example with /model)",
        runtime.provider_name
    ))
}
