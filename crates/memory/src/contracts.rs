//! The types the content guard and the plugin client share: the guard input,
//! the guard size limits, the error kinds the guard returns, and the scope
//! type.

use std::fmt;

pub(crate) const MAX_GUARD_FIELDS: usize = 512;
pub(crate) const MAX_GUARD_BYTES: usize = 64 * 1024;
pub(crate) const MAX_EXACT_GUARD_SPANS: usize = 8192;
pub(crate) const MAX_EXACT_GUARD_VALUES: usize = 64;
/// The longest secret value the exact guard holds. It is the limit of exact
/// redaction in `otto_redact::safetext`, which credential capture in `auth`
/// applies: a value over it is in neither set.
pub(crate) const MAX_EXACT_GUARD_VALUE_BYTES: usize =
    otto_redact::safetext::MAX_DYNAMIC_VALUE_BYTES;

pub const NAMESPACE_WORKSPACE: &str = "workspace";

/// Sentinel category. Errors are compared by `kind`, never by message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    Unavailable,
    SensitiveMemory,
    InvalidRequest,
}

impl ErrorKind {
    pub fn message(self) -> &'static str {
        match self {
            ErrorKind::Unavailable => "memory is unavailable",
            ErrorKind::SensitiveMemory => "memory contains sensitive data",
            ErrorKind::InvalidRequest => "invalid memory request",
        }
    }
}

/// One guard or scope error. `detail` is appended after the category as
/// `category: detail`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub detail: Option<String>,
}

impl Error {
    pub fn new(kind: ErrorKind) -> Self {
        Self { kind, detail: None }
    }

    pub fn detailed(kind: ErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: Some(detail.into()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Some(detail) => write!(formatter, "{}: {detail}", self.kind.message()),
            None => formatter.write_str(self.kind.message()),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid_request(detail: &str) -> Error {
    Error::detailed(ErrorKind::InvalidRequest, detail)
}

pub fn sensitive(category: &str) -> Error {
    Error::detailed(ErrorKind::SensitiveMemory, category)
}

/// The namespace and ID of a memory scope. Rendered as `namespace/id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Scope {
    pub namespace: String,
    pub id: String,
}

impl Scope {
    pub fn new(namespace: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            namespace: namespace.into(),
            id: id.into(),
        }
    }
}

/// 16 random bytes, lowercase hex, used as request IDs.
pub fn new_id() -> Result<String> {
    use std::io::Read;
    let mut raw = [0u8; 16];
    let mut file = std::fs::File::open("/dev/urandom")
        .map_err(|_| Error::detailed(ErrorKind::Unavailable, "generate memory ID"))?;
    file.read_exact(&mut raw)
        .map_err(|_| Error::detailed(ErrorKind::Unavailable, "generate memory ID"))?;
    Ok(raw.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(Debug, Clone)]
pub struct GuardField {
    pub name: String,
    pub value: String,
    pub opaque: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GuardInput {
    pub fields: Vec<GuardField>,
}

#[cfg(test)]
mod tests;
