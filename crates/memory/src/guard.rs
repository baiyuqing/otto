//! The content guards every memory request and result passes through.
//!
//! Nothing the guards reject is sent to or accepted from a memory service. `DefaultGuard`
//! recognises credential shapes; `ExactGuard` recognises the literal secret
//! values the process already holds (API keys, tokens) without keeping them in
//! memory as plaintext. `CompositeGuard` runs both and collapses the error to a
//! sentinel so no rejected span leaks through the message.

use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};

use super::contracts::{
    Error, ErrorKind, GuardInput, MAX_EXACT_GUARD_SPANS, MAX_EXACT_GUARD_VALUE_BYTES,
    MAX_EXACT_GUARD_VALUES, MAX_GUARD_BYTES, MAX_GUARD_FIELDS, Result, invalid_request, sensitive,
};

static GUARD_URI_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:[a-z][a-z0-9+.-]*:)?//[^\s<>"']+"#).expect("guard URI pattern")
});
// Match suffixes of qualified labels (e.g. provider environment variables),
// but not unrelated words like `secret` in `nonsecret`. Chinese needs no word break.
const CREDENTIAL_LABEL: &str = r"(?ix)
    (?: (?:^|[^a-z0-9]) (?:
        api[\s_.-]*(?:key|secret|密钥|金钥)|private[\s_.-]*key|secret[\s_.-]*key|
        (?:access|auth|refresh|session|id|api)[\s_.-]*token|token|
        client[\s_.-]*secret|secret|password|passwd|passphrase|pwd|
        authorization|cookie|bearer
    ) | 密码|密碼|口令|密钥|密鑰|私钥|私鑰|令牌|验证码|驗證碼|助记词|助記詞 )";

static CREDENTIAL_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r#"{CREDENTIAL_LABEL}[\s'"`]*$"#)).expect("credential field pattern")
});
static CREDENTIAL_ASSIGNMENT_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"{CREDENTIAL_LABEL}[\s'"`*]*(?:[:=：＝]|is\s|是|为|為)\s*[^\s,;}}]+"#,
    ))
    .expect("credential assignment pattern")
});
static CREDENTIAL_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)(?:^|[^a-z0-9])(?:
        bearer\s+[a-z0-9._~+/-]{8,}|
        (?:sk-|sk_live_|gh[pousr]_|github_pat_|xox[baprs]-|AIza)[a-z0-9_-]{16,}
    )",
    )
    .expect("credential value pattern")
});
static PRIVATE_KEY_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)-----\s*(?:BEGIN|END)\s+(?:[A-Z0-9]+\s+)*PRIVATE KEY\s*-----")
        .expect("private key pattern")
});

/// A guard inspects request fields and refuses the ones that look like
/// secrets. Implementations must be cheap and allocation-light: they run on
/// every write.
pub trait ContentGuard: Send + Sync {
    fn check(&self, input: &GuardInput) -> Result<()>;
}

/// Shape-based guard: redaction markers, URI userinfo, private key
/// delimiters, credential headers, token shapes and labeled credentials.
pub struct DefaultGuard;

impl ContentGuard for DefaultGuard {
    fn check(&self, input: &GuardInput) -> Result<()> {
        validate_guard_input(input)?;
        for field in &input.fields {
            check_value(&field.value, field.opaque)?;
            // Metadata names and values are separate fields, possibly in
            // different chunks. The value field retains its original key.
            if !field.opaque && !field.value.is_empty() && CREDENTIAL_FIELD.is_match(&field.name) {
                return Err(sensitive("credential field"));
            }
        }
        Ok(())
    }
}

/// The per-field rules of [`DefaultGuard`], without the field-count and
/// byte limits of `GuardInput`.
pub(crate) fn check_value(value: &str, opaque: bool) -> Result<()> {
    if value.contains("[REDACTED]") {
        return Err(sensitive("redaction marker"));
    }
    if has_uri_userinfo(value) {
        return Err(sensitive("URI userinfo"));
    }
    if opaque {
        return Ok(());
    }
    if PRIVATE_KEY_PATTERN.is_match(value) {
        return Err(sensitive("private key delimiter"));
    }
    if has_sensitive_header(value) {
        return Err(sensitive("credential header"));
    }
    if CREDENTIAL_VALUE.is_match(value) {
        return Err(sensitive("credential value"));
    }
    if CREDENTIAL_ASSIGNMENT_PATTERN.is_match(value) {
        return Err(sensitive("credential assignment"));
    }
    Ok(())
}

fn validate_guard_input(input: &GuardInput) -> Result<()> {
    if input.fields.len() > MAX_GUARD_FIELDS {
        return Err(sensitive("field limit"));
    }
    let mut total = 0usize;
    for field in &input.fields {
        if field.value.len() > MAX_GUARD_BYTES.saturating_sub(total) {
            return Err(sensitive("byte limit"));
        }
        total += field.value.len();
    }
    Ok(())
}

fn has_sensitive_header(value: &str) -> bool {
    value.split('\n').any(|line| {
        let line = line.strip_suffix('\r').unwrap_or(line).trim();
        match line.split_once(':') {
            Some((name, rest)) if !rest.trim().is_empty() => matches!(
                name.trim().to_ascii_lowercase().as_str(),
                "authorization" | "proxy-authorization" | "cookie" | "set-cookie"
            ),
            _ => false,
        }
    })
}

fn hierarchical_uri_spans(value: &str) -> Vec<&str> {
    GUARD_URI_PATTERN
        .find_iter(value)
        .map(|found| trim_uri_trailing_punctuation(found.as_str()))
        .filter(|span| !span.is_empty())
        .collect()
}

fn trim_uri_trailing_punctuation(candidate: &str) -> &str {
    let open = candidate.bytes().filter(|byte| *byte == b'[').count();
    let mut close = candidate.bytes().filter(|byte| *byte == b']').count();
    let mut candidate = candidate;
    while let Some(last) = candidate.as_bytes().last() {
        match last {
            b'.' | b',' | b';' | b'!' | b'?' | b')' | b'}' | b'>' => {
                candidate = &candidate[..candidate.len() - 1];
            }
            b']' => {
                if close <= open {
                    return candidate;
                }
                close -= 1;
                candidate = &candidate[..candidate.len() - 1];
            }
            _ => return candidate,
        }
    }
    candidate
}

/// True when the authority component of a hierarchical URI carries userinfo.
/// The authority runs from after `//` to the first `/`, `?` or `#`, and
/// userinfo is whatever precedes an `@` inside it. or `#`, and userinfo is
/// whatever precedes an `@` inside it.
fn has_uri_userinfo(value: &str) -> bool {
    hierarchical_uri_spans(value).iter().any(|span| {
        let Some(position) = span.find("//") else {
            return false;
        };
        let rest = &span[position + 2..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        rest[..authority_end].contains('@')
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ExactFingerprint {
    length: usize,
    digest: [u8; 32],
}

/// Rejects any field, whitespace token, `key: value` tail or URI span that
/// equals a configured secret. Only length-plus-digest fingerprints are kept,
/// so the guard never holds the plaintext itself.
pub struct ExactGuard {
    fingerprints: Vec<ExactFingerprint>,
}

impl ExactGuard {
    pub fn new(values: &[String]) -> Result<Self> {
        if values.len() > MAX_EXACT_GUARD_VALUES {
            return Err(invalid_request(&format!(
                "exact guard value count exceeds {MAX_EXACT_GUARD_VALUES}"
            )));
        }
        let mut fingerprints: Vec<ExactFingerprint> = Vec::with_capacity(values.len());
        for value in values {
            if value.is_empty() || value.len() > MAX_EXACT_GUARD_VALUE_BYTES {
                return Err(invalid_request(&format!(
                    "exact guard value exceeds {MAX_EXACT_GUARD_VALUE_BYTES}"
                )));
            }
            let fingerprint = ExactFingerprint {
                length: value.len(),
                digest: Sha256::digest(value.as_bytes()).into(),
            };
            if !fingerprints.contains(&fingerprint) {
                fingerprints.push(fingerprint);
            }
        }
        Ok(Self { fingerprints })
    }

    fn matches(&self, value: &str) -> bool {
        let digest: [u8; 32] = Sha256::digest(value.as_bytes()).into();
        let mut found = false;
        for fingerprint in &self.fingerprints {
            let mut difference = 0u8;
            for (left, right) in digest.iter().zip(fingerprint.digest.iter()) {
                difference |= left ^ right;
            }
            found |= difference == 0 && value.len() == fingerprint.length;
        }
        found
    }
}

impl ContentGuard for ExactGuard {
    fn check(&self, input: &GuardInput) -> Result<()> {
        validate_guard_input(input)?;
        let mut spans = 0usize;
        let mut check = |value: &str| -> Result<bool> {
            spans += 1;
            if spans > MAX_EXACT_GUARD_SPANS {
                return Err(sensitive("exact span limit"));
            }
            Ok(self.matches(value))
        };
        for field in &input.fields {
            if check(&field.value)? {
                return Err(sensitive("configured value"));
            }
            for token in field.value.split_whitespace() {
                if check(token)? {
                    return Err(sensitive("configured value"));
                }
                let trimmed = token.trim_matches(|character| {
                    matches!(
                        character,
                        '"' | '\''
                            | '('
                            | ')'
                            | '['
                            | ']'
                            | '{'
                            | '}'
                            | '<'
                            | '>'
                            | ','
                            | ';'
                            | '!'
                            | '?'
                            | '.'
                    )
                });
                if trimmed.is_empty() || trimmed == token {
                    continue;
                }
                if check(trimmed)? {
                    return Err(sensitive("configured value"));
                }
            }
            for line in field.value.split('\n') {
                if let Some((_, rest)) = line.split_once(':') {
                    let span = rest.trim();
                    if !span.is_empty() && check(span)? {
                        return Err(sensitive("configured value"));
                    }
                }
            }
            for span in hierarchical_uri_spans(&field.value) {
                if check(span)? {
                    return Err(sensitive("configured value"));
                }
            }
        }
        Ok(())
    }
}

/// Runs each member in order and collapses any failure to a sentinel, so a
/// guard implementation cannot leak the rejected text through its message.
pub struct CompositeGuard {
    members: Vec<Box<dyn ContentGuard>>,
}

impl CompositeGuard {
    pub fn new(members: Vec<Box<dyn ContentGuard>>) -> Self {
        Self { members }
    }
}

impl ContentGuard for CompositeGuard {
    fn check(&self, input: &GuardInput) -> Result<()> {
        if self.members.is_empty() {
            return Err(Error::new(ErrorKind::Unavailable));
        }
        validate_guard_input(input)?;
        for member in &self.members {
            if let Err(error) = member.check(input) {
                return Err(match error.kind {
                    ErrorKind::SensitiveMemory => Error::new(ErrorKind::SensitiveMemory),
                    _ => Error::new(ErrorKind::Unavailable),
                });
            }
        }
        Ok(())
    }
}

/// The guard memory writes pass through: shape rules plus the literal secret
/// values the process holds. Values longer than `MAX_EXACT_GUARD_VALUE_BYTES`
/// are left out of the exact set.
pub fn content_guard(secret_values: &[String]) -> std::result::Result<CompositeGuard, String> {
    let exact_values: Vec<String> = secret_values
        .iter()
        .filter(|value| value.len() <= MAX_EXACT_GUARD_VALUE_BYTES)
        .cloned()
        .collect();
    let exact =
        ExactGuard::new(&exact_values).map_err(|_| "build memory secret guard".to_string())?;
    Ok(CompositeGuard::new(vec![
        Box::new(DefaultGuard),
        Box::new(exact),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::GuardField;

    fn field(name: &str, value: &str, opaque: bool) -> GuardField {
        GuardField {
            name: name.to_string(),
            value: value.to_string(),
            opaque,
        }
    }

    fn input(value: &str, opaque: bool) -> GuardInput {
        GuardInput {
            fields: vec![field("test", value, opaque)],
        }
    }

    #[test]
    fn default_guard_rejects_credential_shapes() {
        let guard = DefaultGuard;
        for (value, category) in [
            ("value [REDACTED] here", "redaction marker"),
            ("see https://user:pw@example.com/x", "URI userinfo"),
            ("-----BEGIN RSA PRIVATE KEY-----", "private key delimiter"),
            ("Authorization: Bearer abc", "credential header"),
            ("api_key = abc123", "credential assignment"),
        ] {
            let error = guard.check(&input(value, false)).expect_err(value);
            assert_eq!(error.kind, ErrorKind::SensitiveMemory);
            assert_eq!(error.detail.as_deref(), Some(category));
        }
    }

    #[test]
    fn rejects_credentials_in_prose_structured_text_and_standalone_tokens() {
        let guard = content_guard(&[]).unwrap();
        for text in [
            "My password is {}",
            "API key: {}",
            "我的登录密码是{}",
            "请记住我的API密钥为{}",
            "私钥：{}",
            "Private Key = {}",
            "{\"clientSecret\": \"{}\"}",
            "export PROVIDER_API_KEY={}",
            "https://example.org/?refresh_token={}",
            "--passphrase={}",
            "`API_KEY`：{}",
            "请记住 token 是{}",
            "Bearer {}",
            "sk-proj-{}",
            "ghp_{}",
        ] {
            let value = text.replace("{}", &"x".repeat(24));
            let error = guard.check(&input(&value, false)).expect_err(text);
            assert_eq!(error.kind, ErrorKind::SensitiveMemory);
            assert_eq!(error.detail, None);
        }
    }

    #[test]
    fn allows_discussion_of_credentials_and_ordinary_preferences() {
        for text in [
            "Use a password manager and rotate API keys.",
            "Ask before generating a private key.",
            "Keep the token budget low; key = tabs.",
            "请使用密码管理器，不要分享 API 密钥或私钥。",
            "记住我喜欢喝咖啡。",
        ] {
            DefaultGuard.check(&input(text, false)).expect(text);
        }
    }

    #[test]
    fn default_guard_skips_shape_rules_for_opaque_fields() {
        let guard = DefaultGuard;
        guard
            .check(&input("api_key = abc123", true))
            .expect("opaque field passes");
        // The marker and userinfo rules still apply to opaque fields.
        assert!(guard.check(&input("[REDACTED]", true)).is_err());
        assert!(guard.check(&input("https://u:p@h/", true)).is_err());
    }

    #[test]
    fn default_guard_accepts_ordinary_text() {
        DefaultGuard
            .check(&input("prefers tabs over spaces", false))
            .expect("plain text");
        DefaultGuard
            .check(&input("see https://example.com/docs", false))
            .expect("plain URI");
    }

    #[test]
    fn exact_guard_matches_whole_fields_tokens_and_spans() {
        let guard = ExactGuard::new(&["sk-secret-value".to_string()]).expect("guard");
        for value in [
            "sk-secret-value",
            "token is sk-secret-value here",
            "token: sk-secret-value",
            "wrapped (sk-secret-value)",
        ] {
            let error = guard.check(&input(value, false)).expect_err(value);
            assert_eq!(error.detail.as_deref(), Some("configured value"));
        }
        guard
            .check(&input("sk-other-value", false))
            .expect("different value");
    }

    #[test]
    fn exact_guard_rejects_oversized_configuration() {
        assert!(ExactGuard::new(&[String::new()]).is_err());
        let values: Vec<String> = (0..MAX_EXACT_GUARD_VALUES + 1)
            .map(|i| i.to_string())
            .collect();
        assert!(ExactGuard::new(&values).is_err());
    }

    #[test]
    fn composite_guard_collapses_member_errors() {
        let composite = CompositeGuard::new(vec![
            Box::new(DefaultGuard),
            Box::new(ExactGuard::new(&["topsecret".to_string()]).expect("guard")),
        ]);
        composite
            .check(&input("ordinary text", false))
            .expect("clean");
        let error = composite
            .check(&input("value topsecret", false))
            .expect_err("secret");
        assert_eq!(error.kind, ErrorKind::SensitiveMemory);
        assert_eq!(error.detail, None);
    }

    #[test]
    fn empty_composite_is_unavailable() {
        let error = CompositeGuard::new(Vec::new())
            .check(&input("x", false))
            .expect_err("no members");
        assert_eq!(error.kind, ErrorKind::Unavailable);
    }

    #[test]
    fn guard_input_limits_are_enforced() {
        let guard = DefaultGuard;
        let many = GuardInput {
            fields: (0..MAX_GUARD_FIELDS + 1)
                .map(|_| field("f", "x", false))
                .collect(),
        };
        assert_eq!(
            guard.check(&many).expect_err("fields").detail.as_deref(),
            Some("field limit")
        );
        let big = GuardInput {
            fields: vec![field("f", &"x".repeat(MAX_GUARD_BYTES + 1), false)],
        };
        assert_eq!(
            guard.check(&big).expect_err("bytes").detail.as_deref(),
            Some("byte limit")
        );
    }

    #[test]
    fn guard_input_limits_are_inclusive() {
        // `MAX_GUARD_FIELDS` fields and `MAX_GUARD_BYTES` bytes are allowed;
        // only a count or total above the limit is refused.
        let fields = GuardInput {
            fields: (0..MAX_GUARD_FIELDS)
                .map(|_| field("f", "x", false))
                .collect(),
        };
        DefaultGuard
            .check(&fields)
            .expect("field count at the limit");
        let one = GuardInput {
            fields: vec![field("f", &"x".repeat(MAX_GUARD_BYTES), false)],
        };
        DefaultGuard
            .check(&one)
            .expect("one field at the byte limit");
        let half = MAX_GUARD_BYTES / 2;
        let two = GuardInput {
            fields: vec![
                field("f", &"x".repeat(half), false),
                field("g", &"y".repeat(MAX_GUARD_BYTES - half), false),
            ],
        };
        DefaultGuard
            .check(&two)
            .expect("two fields summing to the limit");
    }

    #[test]
    fn guard_byte_limit_counts_all_fields_together() {
        // Each field is under the limit, the sum is one byte over it.
        let half = MAX_GUARD_BYTES / 2;
        let over = GuardInput {
            fields: vec![
                field("f", &"x".repeat(half), false),
                field("g", &"y".repeat(MAX_GUARD_BYTES - half + 1), false),
            ],
        };
        let error = DefaultGuard.check(&over).expect_err("sum over the limit");
        assert_eq!(error.kind, ErrorKind::SensitiveMemory);
        assert_eq!(error.detail.as_deref(), Some("byte limit"));
        let three = GuardInput {
            fields: (0..3)
                .map(|_| field("f", &"x".repeat(MAX_GUARD_BYTES / 3 + 1), false))
                .collect(),
        };
        let error = DefaultGuard.check(&three).expect_err("three fields");
        assert_eq!(error.detail.as_deref(), Some("byte limit"));
    }

    #[test]
    fn credential_header_without_a_value_is_allowed() {
        for text in ["Authorization:", "Cookie:   ", "note\nSet-Cookie:\r"] {
            DefaultGuard.check(&input(text, false)).expect(text);
        }
        let error = DefaultGuard
            .check(&input("Cookie: a", false))
            .expect_err("header with value");
        assert_eq!(error.detail.as_deref(), Some("credential header"));
    }

    #[test]
    fn exact_guard_matches_uri_spans_without_trailing_punctuation() {
        // Each text hides the URI inside a token that token trimming and the
        // `key: value` rule do not reduce to the URI, so only the URI span
        // rule can find it.
        let plain = ExactGuard::new(&["https://example.com/a".to_string()]).expect("guard");
        for text in [
            "url=https://example.com/a.",
            "url=https://example.com/a?!",
            "url=https://example.com/a]",
            "url=https://example.com/a).]",
        ] {
            let error = plain.check(&input(text, false)).expect_err(text);
            assert_eq!(error.kind, ErrorKind::SensitiveMemory);
            assert_eq!(error.detail.as_deref(), Some("configured value"));
        }
        // A `]` is removed only while the span holds more `]` than `[`.
        let bracketed = ExactGuard::new(&["https://example.com/[x]".to_string()]).expect("guard");
        let error = bracketed
            .check(&input("url=https://example.com/[x]]", false))
            .expect_err("one unbalanced bracket");
        assert_eq!(error.detail.as_deref(), Some("configured value"));
        bracketed
            .check(&input("url=https://example.com/[x", false))
            .expect("balanced bracket is kept");
        let inner = ExactGuard::new(&["https://example.com/[x".to_string()]).expect("guard");
        inner
            .check(&input("url=https://example.com/[x]]", false))
            .expect("the balanced bracket is not removed");
        inner
            .check(&input("url=https://example.com/[x]", false))
            .expect("a single balanced bracket is not removed");
    }

    #[test]
    fn exact_guard_requires_the_same_digest_not_only_the_same_length() {
        let guard = ExactGuard::new(&["sk-secret-value".to_string()]).expect("guard");
        // 15 bytes, the length of the configured value.
        guard
            .check(&input("ordinary-text-1", false))
            .expect("same length, different value");
        guard
            .check(&input("sk-secret-valu", false))
            .expect("prefix of the value");
    }

    #[test]
    fn exact_guard_checks_key_value_tails() {
        // The value contains a space, so neither the whole field nor any
        // whitespace token equals it; only the `key: value` tail does.
        let guard = ExactGuard::new(&["two words".to_string()]).expect("guard");
        let error = guard
            .check(&input("label: two words", false))
            .expect_err("tail");
        assert_eq!(error.detail.as_deref(), Some("configured value"));
        guard
            .check(&input("note: hello\nlabel:", false))
            .expect("other tails pass");
    }

    fn tokens(count: usize) -> GuardInput {
        input(&vec!["a"; count].join(" "), false)
    }

    #[test]
    fn exact_guard_span_limit_counts_each_check_once() {
        // One field of N untrimmable tokens, no `:` and no URI is checked
        // N + 1 times: the whole field and each token.
        let guard = ExactGuard::new(&["unused-value".to_string()]).expect("guard");
        guard
            .check(&tokens(MAX_EXACT_GUARD_SPANS - 1))
            .expect("checks at the span limit");
        let error = guard
            .check(&tokens(MAX_EXACT_GUARD_SPANS))
            .expect_err("one check over the span limit");
        assert_eq!(error.kind, ErrorKind::SensitiveMemory);
        assert_eq!(error.detail.as_deref(), Some("exact span limit"));
    }

    #[test]
    fn content_guard_keeps_values_up_to_the_exact_limit() {
        let value = "q7Zp-plain-value-93".to_string();
        let at_limit = "v".repeat(MAX_EXACT_GUARD_VALUE_BYTES);
        let over_limit = "w".repeat(MAX_EXACT_GUARD_VALUE_BYTES + 1);
        let guard = content_guard(&[value.clone(), at_limit.clone(), over_limit.clone()])
            .expect("values over the limit are left out");
        for text in [format!("value {value}"), at_limit] {
            let error = guard.check(&input(&text, false)).expect_err("configured");
            assert_eq!(error, Error::new(ErrorKind::SensitiveMemory));
        }
        guard
            .check(&input(&over_limit, false))
            .expect("a value over the limit is not in the exact set");
        content_guard(&[over_limit]).expect("only an oversized value");
    }
}
