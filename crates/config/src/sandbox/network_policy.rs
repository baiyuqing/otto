//! Configuration mirror of the native filtered network policy.

use serde::{Deserialize, Serialize};

use super::{ConfigError, SandboxDriverMode, SandboxNetworkMode};

/// Domain denies take precedence over allows. Local exceptions are independent
/// of domain access and apply only to the listed endpoints.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxNetworkPolicy {
    pub allowed_domains: Vec<String>,
    /// Exact lowercase DNS hosts and decimal TCP ports (`host:port`).
    pub allowed_destinations: Vec<String>,
    pub denied_domains: Vec<String>,
    pub allow_local_binding: bool,
    pub allowed_local_ports: Vec<u16>,
    pub allowed_unix_sockets: Vec<String>,
    pub unknown_domain: String,
}

impl Default for SandboxNetworkPolicy {
    fn default() -> Self {
        Self {
            allowed_domains: Vec::new(),
            allowed_destinations: Vec::new(),
            denied_domains: Vec::new(),
            allow_local_binding: false,
            allowed_local_ports: Vec::new(),
            allowed_unix_sockets: Vec::new(),
            unknown_domain: "deny".into(),
        }
    }
}

impl SandboxNetworkPolicy {
    pub(super) fn resolve_network_policy(
        &self,
        driver: SandboxDriverMode,
        network: SandboxNetworkMode,
    ) -> Result<Self, ConfigError> {
        if network != SandboxNetworkMode::Filtered && self != &Self::default() {
            return Err(ConfigError::new(
                "sandbox.network_policy requires network = 'filtered'",
            ));
        }
        if network == SandboxNetworkMode::Filtered && driver == SandboxDriverMode::Off {
            return Err(ConfigError::new(
                "filtered network requires an enabled sandbox",
            ));
        }
        for (key, domains) in [
            ("allowed_domains", &self.allowed_domains),
            ("denied_domains", &self.denied_domains),
        ] {
            if !domains.iter().all(|domain| valid_domain(domain)) {
                return Err(ConfigError::new(format!(
                    "invalid sandbox.network_policy.{key}"
                )));
            }
        }
        self.validate_destinations()?;
        if !matches!(self.unknown_domain.as_str(), "deny" | "ask") {
            return Err(ConfigError::new(
                "invalid sandbox.network_policy.unknown_domain",
            ));
        }
        if self.allowed_local_ports.contains(&0) {
            return Err(ConfigError::new(
                "invalid sandbox.network_policy.allowed_local_ports",
            ));
        }
        if !self
            .allowed_unix_sockets
            .iter()
            .all(|path| valid_socket(path))
        {
            return Err(ConfigError::new(
                "invalid sandbox.network_policy.allowed_unix_sockets",
            ));
        }
        Ok(self.clone())
    }

    pub(crate) fn validate_destinations(&self) -> Result<(), ConfigError> {
        if self
            .allowed_destinations
            .iter()
            .all(|destination| valid_destination(destination))
        {
            Ok(())
        } else {
            Err(ConfigError::new(
                "invalid sandbox.network_policy.allowed_destinations",
            ))
        }
    }

    /// Whether an explicit deny rule matches this canonical lowercase host.
    pub fn denies_host(&self, host: &str) -> bool {
        self.denied_domains.iter().any(|rule| {
            if let Some(suffix) = rule.strip_prefix('*') {
                host.len() > suffix.len()
                    && host
                        .get(host.len() - suffix.len()..)
                        .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
            } else {
                host.eq_ignore_ascii_case(rule)
            }
        })
    }
}

/// Validates an exact, canonical lowercase DNS host and decimal TCP port.
/// Mirrors `otto_sandbox::network::valid_destination` without a native dependency.
pub fn valid_destination(destination: &str) -> bool {
    let Some((host, port)) = destination.split_once(':') else {
        return false;
    };
    valid_host(host)
        && !host.bytes().any(|byte| byte.is_ascii_uppercase())
        && !port.starts_with('0')
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok()
}

fn valid_domain(pattern: &str) -> bool {
    pattern.len() <= 253 && valid_host(pattern.strip_prefix("*.").unwrap_or(pattern))
}

fn valid_host(domain: &str) -> bool {
    let Some((_, last)) = domain.rsplit_once('.') else {
        return false;
    };
    // Reject address literals, including abbreviated, octal and hexadecimal IPv4.
    domain.len() <= 253
        && !last.bytes().all(|b| b.is_ascii_digit())
        && !last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()))
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn valid_socket(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        path.len() < 104
            && !path.chars().any(char::is_control)
            && !path.contains(['*', '?', '[', ']'])
            && rest.split('/').all(|part| !matches!(part, "" | "." | ".."))
    })
}

#[cfg(test)]
mod tests {
    use crate::{SandboxNetworkMode, parse, resolve_sandbox};

    #[test]
    fn filtered_preserves_both_rule_sets_and_defaults_to_deny() {
        let file = parse(
            "[sandbox]\nnetwork='filtered'\n[sandbox.network_policy]\n\
            allowed_domains=['*.Example.test', 'api.example.test']\n\
            denied_domains=['api.example.test']",
        )
        .unwrap();
        let settings = resolve_sandbox(&file.sandbox, None).unwrap();
        assert_eq!(settings.network, SandboxNetworkMode::Filtered);
        let policy = settings.network_policy;
        assert_eq!(
            policy.allowed_domains,
            ["*.Example.test", "api.example.test"]
        );
        assert!(policy.allowed_destinations.is_empty());
        assert_eq!(policy.denied_domains, ["api.example.test"]);
        assert_eq!(policy.unknown_domain, "deny");
        assert!(!policy.allow_local_binding);
        assert!(resolve_sandbox(&file.sandbox, Some("off")).is_err());
    }

    #[test]
    fn exact_destinations_require_canonical_dns_hosts_and_ports() {
        let prefix = "[sandbox]\nnetwork='filtered'\n[sandbox.network_policy]\n";
        let file = parse(&format!(
            "{prefix}allowed_destinations=['a.test:1', 'api-a.test:65535']"
        ))
        .unwrap();
        assert_eq!(
            resolve_sandbox(&file.sandbox, None)
                .unwrap()
                .network_policy
                .allowed_destinations,
            ["a.test:1", "api-a.test:65535"]
        );
        for rejected in [
            "a.test",
            "a.test:",
            "A.test:443",
            "*.a.test:443",
            "a.test.:443",
            "localhost:443",
            "127.1:443",
            "a.0x1:443",
            "a.0x:443",
            "[::1]:443",
            "a.test:0",
            "a.test:0443",
            "a.test:65536",
            "a.test:+443",
            "a.test:443 ",
            "a.test:443:443",
            "https://a.test:443",
        ] {
            let error = parse(&format!("{prefix}allowed_destinations=['{rejected}']")).unwrap_err();
            assert_eq!(
                error.to_string(),
                "invalid sandbox.network_policy.allowed_destinations",
                "{rejected}"
            );
        }
    }

    #[test]
    fn invalid_or_inactive_policy_fails_closed() {
        for input in [
            "network='filtered'\ndriver='off'",
            "network='allow'\nnetwork_policy.allow_local_binding=true",
            "network='deny'\nnetwork_policy.denied_domains=['a.test']",
            "network='allow'\nnetwork_policy.allowed_destinations=['a.test:443']",
            "network_policy.unknown_domain='ask'",
        ] {
            let file = parse(&format!("[sandbox]\n{input}")).unwrap();
            assert!(resolve_sandbox(&file.sandbox, None).is_err(), "{input}");
        }
        let prefix = "[sandbox]\nnetwork='filtered'\n[sandbox.network_policy]\n";
        for input in [
            "unknown_domains='ask'",
            "allowed_local_ports=[65536]",
            "allowed_local_ports=[-1]",
        ] {
            assert!(parse(&format!("{prefix}{input}")).is_err(), "{input}");
        }
        for input in [
            "unknown_domain='allow'",
            "allowed_local_ports=[0]",
            "denied_domains=['*']",
            "allowed_unix_sockets=['relative']",
            "allowed_unix_sockets=['/tmp/*.sock']",
            "allowed_unix_sockets=['/tmp/../secret']",
        ] {
            let file = parse(&format!("{prefix}{input}")).unwrap();
            assert!(resolve_sandbox(&file.sandbox, None).is_err(), "{input}");
        }
        for domain in [
            "",
            "localhost",
            "*.test",
            "127.0.0.1",
            "127.1",
            "*.0x7f.0x1",
            "[::1]",
            "host.test.",
            "café.test",
            "-a.test",
            "a-.test",
            "a..test",
            "a_b.test",
            "foo.*.test",
            "**.a.test",
            "a.test:80",
            "https://a.test",
        ] {
            let file = parse(&format!("{prefix}allowed_domains=['{domain}']")).unwrap();
            assert!(resolve_sandbox(&file.sandbox, None).is_err(), "{domain}");
        }
    }
}
