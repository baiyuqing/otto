//! The sandbox status a frontend and the system prompt both read.
//!
//! It lives here rather than beside the session lifecycle in `otto-controller`
//! because the system prompt and the REPL status line both need it, and it is
//! a plain value with no dependency on that lifecycle.

/// Filesystem policy of ordinary Seatbelt Bash, shared by the live status and configuration preview.
pub const SEATBELT_FILESYSTEM: &str = "Bash reads: host files except denied paths (not limited to the workspace).\n\
    Bash writes: workspace, admitted worktrees and private tmp/cache; Git config and hooks are protected.";

/// Which confinement the process actually got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxMode {
    Seatbelt,
    Off,
    /// No sandbox could be established, so `bash` is not offered at all.
    #[default]
    Unavailable,
}

impl SandboxMode {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Seatbelt => "seatbelt",
            Self::Off => "off",
            Self::Unavailable => "unavailable",
        }
    }
}

/// What the confined child may reach on the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxNetwork {
    Allowed,
    Denied,
    Filtered,
    /// No confinement, so nothing is restricted.
    #[default]
    Unconfined,
}

impl SandboxNetwork {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Filtered => "filtered",
            Self::Unconfined => "unconfined",
        }
    }
}

/// Why no sandbox could be established. `None` is the only valid value when
/// the mode is not [`SandboxMode::Unavailable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxReason {
    #[default]
    None,
    UnsupportedPlatform,
    SeatbeltMissing,
    SelfTestFailed,
    RuntimeFailure,
    InvalidShell,
    EnvironmentRejected,
    PolicyUnsupported,
}

impl SandboxReason {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::UnsupportedPlatform => "unsupported-platform",
            Self::SeatbeltMissing => "seatbelt-missing",
            Self::SelfTestFailed => "self-test-failed",
            Self::RuntimeFailure => "runtime-failure",
            Self::InvalidShell => "invalid-shell",
            Self::EnvironmentRejected => "environment-rejected",
            Self::PolicyUnsupported => "policy-unsupported",
        }
    }
}

impl From<crate::UnavailableReason> for SandboxReason {
    fn from(reason: crate::UnavailableReason) -> Self {
        use crate::UnavailableReason as Native;
        match reason {
            Native::UnsupportedPlatform => Self::UnsupportedPlatform,
            Native::SeatbeltMissing => Self::SeatbeltMissing,
            Native::SelfTestFailed => Self::SelfTestFailed,
            Native::RuntimeFailure => Self::RuntimeFailure,
            Native::InvalidShell => Self::InvalidShell,
            Native::EnvironmentRejected => Self::EnvironmentRejected,
            Native::PolicyUnsupported => Self::PolicyUnsupported,
        }
    }
}

/// The sandbox status of one process run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SandboxInfo {
    pub mode: SandboxMode,
    pub network: SandboxNetwork,
    pub bash_available: bool,
    pub reason: SandboxReason,
    /// Configured `read_paths` entries, as written, that lie below no denied
    /// path; the profile omits them.
    pub inert_read_paths: Vec<String>,
    /// Built-in read denylist entries, as `~/...` text, that contain a
    /// writable root; the profile omits them.
    pub skipped_deny_paths: Vec<String>,
    /// Effective rules on the excluded executor, when known to the frontend.
    pub excluded_commands: Option<Vec<String>>,
    /// Reload receipt only; never a failure to apply the replacement.
    pub retired_cleanup_failed: bool,
}

impl SandboxInfo {
    /// The status line a frontend prints.
    pub fn summary(&self) -> &'static str {
        match (self.mode, self.network, self.bash_available) {
            (SandboxMode::Seatbelt, SandboxNetwork::Allowed, true) => {
                "seatbelt · workspace-write · network allowed"
            }
            (SandboxMode::Seatbelt, SandboxNetwork::Denied, true) => {
                "seatbelt · workspace-write · network denied"
            }
            (SandboxMode::Seatbelt, SandboxNetwork::Filtered, true) => {
                "seatbelt · workspace-write · network filtered"
            }
            (SandboxMode::Off, SandboxNetwork::Unconfined, true) => {
                "sandbox off · WARNING: bash is unsandboxed"
            }
            _ => "bash disabled · sandbox unavailable",
        }
    }

    /// The command result, distinct from the ongoing status in `summary`.
    pub fn reload_summary(&self) -> String {
        if self.retired_cleanup_failed {
            format!(
                "{} · new policy active; warning: previous sandbox cleanup failed",
                self.summary()
            )
        } else {
            self.summary().into()
        }
    }

    /// What the main session's ordinary Bash executor permits. Not the policy
    /// for native file tools, external agents or a narrowed subagent.
    pub fn bash_boundary(&self) -> String {
        match (self.mode, self.network, self.bash_available) {
            (
                SandboxMode::Seatbelt,
                SandboxNetwork::Allowed | SandboxNetwork::Denied | SandboxNetwork::Filtered,
                true,
            ) => {
                let mut text = SEATBELT_FILESYSTEM.to_string();
                match &self.excluded_commands {
                    Some(rules) if rules.is_empty() => text.push_str("\nExcluded commands: none."),
                    Some(rules) => {
                        text.push_str("\nRun outside Seatbelt when matched:");
                        for rule in rules {
                            text.push_str(&format!("\n  {rule:?}"));
                        }
                    }
                    None => text.push_str(
                        "\nCommands matching active excluded_commands rules run outside Seatbelt.",
                    ),
                }
                text
            }
            (SandboxMode::Off, SandboxNetwork::Unconfined, true) => {
                "Bash runs as your user; Otto does not restrict its filesystem or network access."
                    .into()
            }
            _ => "No Bash commands can run; file tools have their own workspace boundary.".into(),
        }
    }

    /// The compact status a footer shows.
    pub fn status_summary(&self) -> &'static str {
        match (self.mode, self.network, self.bash_available) {
            (SandboxMode::Seatbelt, SandboxNetwork::Allowed, true) => "sb · write · net",
            (SandboxMode::Seatbelt, SandboxNetwork::Denied, true) => "sb · write · no-net",
            (SandboxMode::Seatbelt, SandboxNetwork::Filtered, true) => "sb · write · filtered",
            _ => self.summary(),
        }
    }

    /// The machine-readable reason, empty unless the sandbox is unavailable.
    pub fn reason_code(&self) -> &'static str {
        if self.mode != SandboxMode::Unavailable {
            return "";
        }
        match self.reason {
            SandboxReason::None => SandboxReason::RuntimeFailure.as_str(),
            reason => reason.as_str(),
        }
    }

    /// The status a run reports when no sandbox could be established.
    pub fn unavailable(reason: SandboxReason) -> Self {
        Self {
            mode: SandboxMode::Unavailable,
            network: SandboxNetwork::Unconfined,
            bash_available: false,
            reason,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sandbox_state_has_its_own_summary() {
        let seatbelt_allowed = SandboxInfo {
            mode: SandboxMode::Seatbelt,
            network: SandboxNetwork::Allowed,
            bash_available: true,
            reason: SandboxReason::None,
            ..Default::default()
        };
        assert_eq!(
            seatbelt_allowed.summary(),
            "seatbelt · workspace-write · network allowed"
        );
        assert_eq!(seatbelt_allowed.status_summary(), "sb · write · net");
        assert_eq!(seatbelt_allowed.reason_code(), "");

        let denied = SandboxInfo {
            network: SandboxNetwork::Denied,
            ..seatbelt_allowed.clone()
        };
        assert_eq!(
            denied.summary(),
            "seatbelt · workspace-write · network denied"
        );
        assert_eq!(denied.status_summary(), "sb · write · no-net");

        let off = SandboxInfo {
            mode: SandboxMode::Off,
            network: SandboxNetwork::Unconfined,
            bash_available: true,
            reason: SandboxReason::None,
            ..Default::default()
        };
        assert_eq!(off.summary(), "sandbox off · WARNING: bash is unsandboxed");
        assert_eq!(
            off.status_summary(),
            "sandbox off · WARNING: bash is unsandboxed"
        );

        let unavailable = SandboxInfo::unavailable(SandboxReason::SelfTestFailed);
        assert_eq!(unavailable.summary(), "bash disabled · sandbox unavailable");
        assert_eq!(
            unavailable.status_summary(),
            "bash disabled · sandbox unavailable"
        );
        assert_eq!(unavailable.reason_code(), "self-test-failed");
    }

    #[test]
    fn an_unavailable_sandbox_without_a_reason_reports_a_runtime_failure() {
        let info = SandboxInfo::default();
        assert_eq!(info.mode, SandboxMode::Unavailable);
        assert_eq!(info.reason_code(), "runtime-failure");
    }

    #[test]
    fn a_mismatched_state_never_claims_bash_is_confined() {
        // Seatbelt with an unconfined network, or an off sandbox with a
        // denied one, are states the runtime never produces; both must fall
        // through to the unavailable summary rather than claim confinement.
        let bogus = SandboxInfo {
            mode: SandboxMode::Seatbelt,
            network: SandboxNetwork::Unconfined,
            bash_available: true,
            reason: SandboxReason::None,
            ..Default::default()
        };
        assert_eq!(bogus.summary(), "bash disabled · sandbox unavailable");
    }

    #[test]
    fn modes_and_networks_have_their_wire_strings() {
        for (mode, text) in [
            (SandboxMode::Seatbelt, "seatbelt"),
            (SandboxMode::Off, "off"),
            (SandboxMode::Unavailable, "unavailable"),
        ] {
            assert_eq!(mode.as_str(), text);
        }
        for (network, text) in [
            (SandboxNetwork::Allowed, "allowed"),
            (SandboxNetwork::Denied, "denied"),
            (SandboxNetwork::Filtered, "filtered"),
            (SandboxNetwork::Unconfined, "unconfined"),
        ] {
            assert_eq!(network.as_str(), text);
        }
    }

    #[test]
    fn every_unavailable_reason_keeps_its_name() {
        use crate::UnavailableReason as Native;
        for native in [
            Native::UnsupportedPlatform,
            Native::SeatbeltMissing,
            Native::SelfTestFailed,
            Native::RuntimeFailure,
            Native::InvalidShell,
            Native::EnvironmentRejected,
            Native::PolicyUnsupported,
        ] {
            assert_eq!(SandboxReason::from(native).as_str(), native.as_str());
        }
    }

    #[test]
    fn the_reload_summary_adds_the_cleanup_warning_only_when_flagged() {
        let mut info = SandboxInfo {
            mode: SandboxMode::Seatbelt,
            network: SandboxNetwork::Denied,
            bash_available: true,
            ..Default::default()
        };
        assert_eq!(
            info.reload_summary(),
            "seatbelt · workspace-write · network denied"
        );
        info.retired_cleanup_failed = true;
        assert_eq!(
            info.reload_summary(),
            "seatbelt · workspace-write · network denied · new policy active; \
             warning: previous sandbox cleanup failed"
        );
    }

    #[test]
    fn the_bash_boundary_describes_each_state() {
        let seatbelt = |network, excluded_commands| SandboxInfo {
            mode: SandboxMode::Seatbelt,
            network,
            bash_available: true,
            excluded_commands,
            ..Default::default()
        };
        let filtered = seatbelt(SandboxNetwork::Filtered, None);
        assert_eq!(
            filtered.summary(),
            "seatbelt · workspace-write · network filtered"
        );
        assert_eq!(filtered.status_summary(), "sb · write · filtered");
        for network in [
            SandboxNetwork::Allowed,
            SandboxNetwork::Denied,
            SandboxNetwork::Filtered,
        ] {
            assert_eq!(
                seatbelt(network, None).bash_boundary(),
                format!(
                    "{SEATBELT_FILESYSTEM}\nCommands matching active excluded_commands rules run \
                     outside Seatbelt."
                )
            );
        }
        assert_eq!(
            seatbelt(SandboxNetwork::Denied, Some(Vec::new())).bash_boundary(),
            format!("{SEATBELT_FILESYSTEM}\nExcluded commands: none.")
        );
        assert_eq!(
            seatbelt(
                SandboxNetwork::Allowed,
                Some(vec!["git push".into(), "say \"hi\"".into()])
            )
            .bash_boundary(),
            format!(
                "{SEATBELT_FILESYSTEM}\nRun outside Seatbelt when matched:\n  \"git push\"\n  \
                 \"say \\\"hi\\\"\""
            )
        );

        let off = SandboxInfo {
            mode: SandboxMode::Off,
            network: SandboxNetwork::Unconfined,
            bash_available: true,
            ..Default::default()
        };
        assert_eq!(
            off.bash_boundary(),
            "Bash runs as your user; Otto does not restrict its filesystem or network access."
        );
        let no_bash = "No Bash commands can run; file tools have their own workspace boundary.";
        assert_eq!(
            SandboxInfo::unavailable(SandboxReason::SeatbeltMissing).bash_boundary(),
            no_bash
        );
        // A Seatbelt state whose bash never came up offers no boundary.
        let disabled = SandboxInfo {
            bash_available: false,
            ..seatbelt(SandboxNetwork::Allowed, None)
        };
        assert_eq!(disabled.bash_boundary(), no_bash);
    }
}
