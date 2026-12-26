//! Fixed operation routes beneath a validated provider base.

use reqwest::Url;

/// Append adapter-owned path segments without reparsing an authority. Model
/// names, catalog cursors and request bodies never participate in routing.
pub(super) fn route(base: &Url, segments: &[&str]) -> Url {
    let mut target = base.clone();
    target
        .path_segments_mut()
        .expect("validated HTTP(S) provider base")
        .pop_if_empty()
        .extend(segments.iter().copied());
    target
}

/// Do not expose reqwest diagnostics or their causes: they can contain URLs
/// (including redirect targets), request data and peer details.
pub(super) fn transport_reason(error: &reqwest::Error) -> &'static str {
    if error.is_redirect() {
        "provider redirects are disabled"
    } else if error.is_timeout() {
        "request timeout"
    } else if error.is_connect() {
        "connection failed; check provider settings or connectivity"
    } else if error.is_builder() {
        "invalid provider request; check provider settings"
    } else {
        "provider transport failed; check connectivity"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_keep_the_configured_origin_and_encoded_prefix() {
        let base = Url::parse("http://[::1]:8080/tenant%2Fwest/").unwrap();
        let target = route(&base, &["v1", "messages"]);
        assert_eq!(target.origin(), base.origin());
        assert_eq!(target.path(), "/tenant%2Fwest/v1/messages");
    }
}
