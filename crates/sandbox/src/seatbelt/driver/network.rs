//! One authenticated proxy per invocation. No mutable session-global grants,
//! no credentials persisted in generated profiles or in the executor snapshot.
use super::*;
use crate::network::{NetworkPolicy, Proxy};

impl SeatbeltDriver {
    pub fn network_policy(&self) -> NetworkPolicy {
        self.profile
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .options
            .network_policy
            .clone()
    }

    pub(super) async fn prepare_network(
        &self,
        request: &mut Request,
    ) -> Result<Option<Proxy>, Error> {
        if self.network() != Some(NetworkMode::Filtered) {
            return if request.network_destination.is_none() {
                Ok(None)
            } else {
                Err(Error::InvalidRequest)
            };
        }
        let mut policy = self.network_policy();
        // Apply the current policy to the session snapshot on every dispatch.
        // A newly denied host must not disable unrelated sandboxed commands.
        for destination in request.session_destinations.drain(..) {
            if policy.accepts_grant(&destination) {
                policy.allowed_destinations.push(destination);
            }
        }
        let grant = request.network_destination.take();
        if grant.as_deref().is_some_and(|d| !policy.accepts_grant(d)) {
            return Err(Error::InvalidRequest);
        }
        let proxy = Proxy::start(policy, grant)
            .await
            .map_err(|_| Error::unavailable(UnavailableReason::RuntimeFailure))?;
        proxy_environment(&mut request.env, &proxy);
        Ok(Some(proxy))
    }
}

fn proxy_environment(environment: &mut Vec<String>, proxy: &Proxy) {
    environment.retain(|entry| {
        !entry.split_once('=').is_some_and(|(name, _)| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "http_proxy" | "https_proxy" | "all_proxy" | "no_proxy"
            )
        })
    });
    let endpoint = format!("otto:{}@127.0.0.1:{}", proxy.token(), proxy.port());
    for name in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        environment.push(format!("{name}=http://{endpoint}"));
    }
    for name in ["ALL_PROXY", "all_proxy"] {
        environment.push(format!("{name}=socks5h://{endpoint}"));
    }
}
