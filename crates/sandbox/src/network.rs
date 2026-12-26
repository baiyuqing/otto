//! Destination policy for a restricted command. The OS restricts socket access;
//! this policy is applied again to each authenticated proxy request before DNS.

#[cfg(any(target_os = "macos", test))]
mod proxy;
#[cfg(target_os = "macos")]
pub(crate) use proxy::Proxy;

/// The default filtered policy grants no destinations. Local exceptions are
/// direct Seatbelt grants, not subject to proxy domain matching.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkPolicy {
    pub allowed_domains: Vec<String>,
    pub denied_domains: Vec<String>,
    pub allow_local_binding: bool,
    pub allowed_local_ports: Vec<u16>,
    pub allowed_unix_sockets: Vec<String>,
    pub unknown_domain: String,
}

impl Default for NetworkPolicy {
    fn default() -> Self {
        Self {
            allowed_domains: Vec::new(),
            denied_domains: Vec::new(),
            allow_local_binding: false,
            allowed_local_ports: Vec::new(),
            allowed_unix_sockets: Vec::new(),
            unknown_domain: "deny".into(),
        }
    }
}

/// Exactly one canonical lowercase host and decimal port. A grant may not
/// contain a wildcard, URL, trailing dot, leading zero or IP address.
pub fn valid_destination(destination: &str) -> bool {
    let Some((host, port)) = destination.split_once(':') else {
        return false;
    };
    normalize_host(host).as_deref() == Some(host)
        && !port.starts_with('0')
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok()
}

fn normalize_host(host: &str) -> Option<String> {
    if host.len() > 253 || !host.contains('.') {
        return None;
    }
    for label in host.split('.') {
        if !(1..=63).contains(&label.len())
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
    }
    // No numeric final label, including legacy hex address components.
    let last = host.rsplit('.').next()?;
    if last.bytes().all(|b| b.is_ascii_digit())
        || last.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("0x"))
            && last[2..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

#[cfg(any(target_os = "macos", test))]
fn matches_any(host: &str, rules: &[String]) -> bool {
    rules.iter().any(|rule| {
        if let Some(suffix) = rule.strip_prefix('*') {
            host.len() > suffix.len()
                && host[host.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        } else {
            host.eq_ignore_ascii_case(rule)
        }
    })
}

#[cfg(any(target_os = "macos", test))]
impl NetworkPolicy {
    // Validate at the enforcement boundary, including callers other than the
    // config loader (persisted settings, reload and direct driver users).
    pub(crate) fn valid(&self) -> bool {
        matches!(self.unknown_domain.as_str(), "deny" | "ask")
            && self
                .allowed_domains
                .iter()
                .chain(&self.denied_domains)
                .all(|rule| {
                    rule.len() <= 253
                        && normalize_host(rule.strip_prefix("*.").unwrap_or(rule)).is_some()
                })
            && !self.allowed_local_ports.contains(&0)
            && self.allowed_unix_sockets.iter().all(|s| {
                s.starts_with('/')
                    && s.len() < 104
                    && !s.contains(['*', '?', '[', ']'])
                    && !s.chars().any(char::is_control)
                    && s[1..]
                        .split('/')
                        .all(|part| !matches!(part, "" | "." | ".."))
            })
    }

    pub(crate) fn accepts_grant(&self, destination: &str) -> bool {
        self.unknown_domain == "ask"
            && valid_destination(destination)
            && destination
                .split_once(':')
                .is_some_and(|(host, _)| !matches_any(host, &self.denied_domains))
    }

    fn permits(&self, host: &str, port: u16, grant: Option<&str>) -> bool {
        let Some(host) = normalize_host(host) else {
            return false;
        };
        port != 0
            && !matches_any(&host, &self.denied_domains)
            && (matches_any(&host, &self.allowed_domains)
                || (self.unknown_domain == "ask"
                    && grant.is_some_and(|d| d == format!("{host}:{port}"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_canonical_grants() {
        for bad in [
            "localhost:80",
            "127.1:80",
            "0177.0.1:80",
            "0x7f.0x1:80",
            "[::1]:80",
            "*.example.org:80",
            "a.test.:80",
            "Example.org:443",
            "a.test:080",
            "a.test:+80",
            "a.test:0",
            "a.test:65536",
            "a.test:80/path",
            "https://host.test:80",
            "a..test:80",
            "-bad.test:1",
            "a.test\n:80",
            "a.test:",
        ] {
            assert!(!valid_destination(bad), "{bad:?}");
        }
        assert!(valid_destination("xn--a.example:65535"));
    }

    #[test]
    fn default_deny_suffix_boundaries_and_explicit_denial_precedence() {
        let mut policy = NetworkPolicy::default();
        assert!(policy.valid());
        let grant = Some("blocked.example.org:443");
        assert!(!policy.permits("blocked.example.org", 443, grant));
        policy.allowed_domains = vec!["*.Example.org".into(), "exact.test".into()];
        policy.denied_domains = vec!["blocked.example.org".into()];
        policy.unknown_domain = "ask".into();
        assert!(policy.permits("one.two.EXAMPLE.org", 443, None));
        assert!(policy.permits("EXACT.test", 443, None));
        for host in [
            "example.org",
            "notexample.org",
            "x.exact.test",
            "x.example.org.other",
            "blocked.example.org",
        ] {
            assert!(!policy.permits(host, 443, grant));
        }
        assert!(!policy.accepts_grant("blocked.example.org:443"));
        let approved = Some("new.test:443");
        assert!(policy.accepts_grant("new.test:443"));
        assert!(policy.permits("new.test", 443, approved));
        assert!(!policy.permits("new.test", 80, approved));
        assert!(!policy.permits("sub.new.test", 443, approved));
        policy.allowed_unix_sockets.push("/tmp/../socket".into());
        assert!(!policy.valid());
    }
}
