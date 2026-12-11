//! Profiles for write scopes narrower than the workspace.
//!
//! The base profile renders [`WriteScope::Workspace`]. A request with another
//! scope runs under a profile generated from the same options with that scope,
//! written beside the base profile as `scope-<n>.sb`. The first request for a
//! scope generates the profile and runs the self-test under it; later requests
//! reuse it until [`SeatbeltDriver::reconfigure`] changes the base options.

use std::collections::HashMap;

use super::*;
use crate::sandbox::WriteScope;

/// The profiles generated for non-default write scopes, by scope.
#[derive(Debug, Default)]
pub(super) struct ScopedProfiles {
    /// The number in the next profile leaf name.
    next: u64,
    /// The leaf name and the path of each scope's profile.
    profiles: HashMap<WriteScope, (String, String)>,
}

impl SeatbeltDriver {
    /// The profile path a request with `scope` runs under.
    ///
    /// [`WriteScope::Workspace`] is the base profile. Any other scope gets a
    /// profile generated from the options now in effect; it is written, then
    /// proven by the self-test, and only then cached. A failure removes the
    /// file and returns the error; nothing is cached, so the next request for
    /// the scope tries again.
    ///
    /// Concurrency: one lock serializes generation, so two first requests for
    /// one scope produce one profile. Requests with the base scope never take
    /// the lock.
    pub(super) async fn profile_for(
        &self,
        scope: &WriteScope,
        cancel: &CancellationToken,
    ) -> Result<String, Error> {
        if *scope == WriteScope::Workspace {
            return Ok(self.profile_path.clone());
        }
        let mut scoped = self.scoped.lock().await;
        if let Some((_, path)) = scoped.profiles.get(scope) {
            return Ok(path.clone());
        }
        let options = profile::Options {
            write_scope: scope.clone(),
            ..self
                .profile
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .options
                .clone()
        };
        let generated = profile::generate(&options)
            .map_err(|_| Error::unavailable(UnavailableReason::PolicyUnsupported))?;
        let leaf = format!("scope-{}.sb", scoped.next);
        scoped.next += 1;
        let path = self
            .state
            .create_scoped_profile(&leaf, generated.text.as_bytes())
            .map_err(|_| Error::unavailable(UnavailableReason::SelfTestFailed))?;
        if let Err(error) = self.run_self_test(&path, scope, cancel).await {
            let _ = self.state.remove_scoped_profile(&leaf);
            return Err(error);
        }
        scoped.profiles.insert(scope.clone(), (leaf, path.clone()));
        Ok(path)
    }

    /// Removes every scoped profile, so the next request for each scope
    /// regenerates it from the options now in effect. A file that cannot be
    /// removed stays until the private state tree is removed at close.
    pub(super) async fn discard_scoped_profiles(&self) {
        let mut scoped = self.scoped.lock().await;
        for (_, (leaf, _)) in scoped.profiles.drain() {
            let _ = self.state.remove_scoped_profile(&leaf);
        }
    }

    /// The scopes that have a cached profile, for tests.
    #[cfg(test)]
    pub(super) async fn scoped_profile_paths(&self) -> Vec<String> {
        let scoped = self.scoped.lock().await;
        let mut paths: Vec<String> = scoped
            .profiles
            .values()
            .map(|(_, path)| path.clone())
            .collect();
        paths.sort();
        paths
    }
}
