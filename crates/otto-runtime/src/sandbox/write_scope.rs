//! Which workspace paths a confined command may write.
//!
//! A [`WriteScope`] travels with each [`super::Request`]. `Workspace` is the
//! session default: the workspace roots and the private directories are
//! writable. The narrower scopes are rendered into a separate Seatbelt profile;
//! every other driver refuses them with [`super::Error::WriteScopeUnsupported`].
//!
//! A [`WritePattern`] is a workspace-relative glob with one meaning shared by
//! the file tools, the Seatbelt rules and the workflow overlap check:
//!
//! - the pattern is `/`-separated segments, none empty, `.` or `..`;
//! - a segment `**` matches any number of whole path segments, including none;
//! - inside any other segment `*` matches any run of characters other than
//!   `/`, including an empty run;
//! - every other character is literal.

use std::fmt;

/// The workspace paths a command may write, beyond the inherited output
/// streams.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum WriteScope {
    /// The workspace roots and the private temporary and cache directories.
    #[default]
    Workspace,
    /// Only the private temporary and cache directories.
    PrivateOnly,
    /// The private directories and the workspace paths matching these
    /// patterns.
    Paths(Vec<WritePattern>),
}

impl WriteScope {
    /// Whether this scope lets a command write the workspace-relative path
    /// `relative` (clean, `/`-separated). Protected Git paths are denied by
    /// every scope and are not modeled here.
    pub(crate) fn permits(&self, relative: &str) -> bool {
        match self {
            Self::Workspace => true,
            Self::PrivateOnly => false,
            Self::Paths(patterns) => patterns.iter().any(|pattern| pattern.matches(relative)),
        }
    }
}

/// Why a pattern was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("write path pattern {pattern:?} is invalid: {reason}")]
pub struct InvalidPattern {
    pattern: String,
    reason: &'static str,
}

/// One validated workspace-relative write pattern; see the module docs for
/// its syntax.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WritePattern(String);

/// One segment of a [`WritePattern`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PatternSegment<'a> {
    /// `**`: any number of whole segments.
    AnyDepth,
    /// Exactly one segment; `*` matches within it.
    Glob(&'a str),
}

const ANY_DEPTH: &str = "**";

impl WritePattern {
    /// Validates `text`. Rejects an empty pattern, an absolute path, a
    /// backslash, a NUL or other control character, an empty, `.` or `..`
    /// segment, and a segment that contains `**` but is not exactly `**`.
    pub fn parse(text: &str) -> Result<Self, InvalidPattern> {
        let invalid = |reason| {
            Err(InvalidPattern {
                pattern: text.to_string(),
                reason,
            })
        };
        if text.is_empty() {
            return invalid("the pattern is empty");
        }
        if text.starts_with('/') {
            return invalid("the pattern must be workspace-relative");
        }
        if text.contains('\\') {
            return invalid("the pattern must use `/` separators");
        }
        if text
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
        {
            return invalid("the pattern contains a control character");
        }
        for segment in text.split('/') {
            match segment {
                "" => return invalid("the pattern has an empty segment"),
                "." | ".." => return invalid("the pattern has a `.` or `..` segment"),
                ANY_DEPTH => {}
                other if other.contains(ANY_DEPTH) => {
                    return invalid("`**` must be a whole segment");
                }
                _ => {}
            }
        }
        Ok(Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn segments(&self) -> impl Iterator<Item = PatternSegment<'_>> {
        self.0.split('/').map(|segment| {
            if segment == ANY_DEPTH {
                PatternSegment::AnyDepth
            } else {
                PatternSegment::Glob(segment)
            }
        })
    }

    /// Whether the workspace-relative `path` matches. `path` must be clean:
    /// `/`-separated with no empty, `.` or `..` segment; anything else does
    /// not match. The empty path and `.` name the workspace root.
    pub fn matches(&self, path: &str) -> bool {
        let names: Vec<&str> = if path.is_empty() || path == "." {
            Vec::new()
        } else {
            path.split('/').collect()
        };
        if names
            .iter()
            .any(|name| name.is_empty() || *name == "." || *name == "..")
        {
            return false;
        }
        let segments: Vec<PatternSegment<'_>> = self.segments().collect();
        sequences_match(&segments, &names)
    }

    /// Whether some path matches both patterns.
    pub fn overlaps(&self, other: &Self) -> bool {
        let left: Vec<PatternSegment<'_>> = self.segments().collect();
        let right: Vec<PatternSegment<'_>> = other.segments().collect();
        let mut seen = std::collections::HashSet::new();
        sequences_overlap(&left, &right, 0, 0, &mut seen)
    }
}

impl fmt::Display for WritePattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Matches pattern segments against path names; `**` consumes any number of
/// names.
fn sequences_match(segments: &[PatternSegment<'_>], names: &[&str]) -> bool {
    // reachable[j]: the pattern prefix processed so far can consume names[..j].
    let mut reachable = vec![false; names.len() + 1];
    reachable[0] = true;
    for segment in segments {
        let mut next = vec![false; names.len() + 1];
        match segment {
            PatternSegment::AnyDepth => {
                let mut any = false;
                for (index, slot) in next.iter_mut().enumerate() {
                    any |= reachable[index];
                    *slot = any;
                }
            }
            PatternSegment::Glob(glob) => {
                for (index, name) in names.iter().enumerate() {
                    next[index + 1] = reachable[index] && glob_matches(glob, name);
                }
            }
        }
        reachable = next;
    }
    reachable[names.len()]
}

/// Whether the single-segment glob matches `name`; `*` matches any run.
fn glob_matches(glob: &str, name: &str) -> bool {
    let glob: Vec<char> = glob.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let mut reachable = vec![false; name.len() + 1];
    reachable[0] = true;
    for symbol in &glob {
        let mut next = vec![false; name.len() + 1];
        if *symbol == '*' {
            let mut any = false;
            for (index, slot) in next.iter_mut().enumerate() {
                any |= reachable[index];
                *slot = any;
            }
        } else {
            for (index, character) in name.iter().enumerate() {
                next[index + 1] = reachable[index] && character == symbol;
            }
        }
        reachable = next;
    }
    reachable[name.len()]
}

/// Whether some name sequence matches both segment lists: a search over the
/// product of the two pattern automata, where `**` loops on any name and
/// may be left without consuming one.
fn sequences_overlap(
    left: &[PatternSegment<'_>],
    right: &[PatternSegment<'_>],
    i: usize,
    j: usize,
    seen: &mut std::collections::HashSet<(usize, usize)>,
) -> bool {
    if !seen.insert((i, j)) {
        return false;
    }
    if i == left.len() && j == right.len() {
        return true;
    }
    let left_any = left.get(i) == Some(&PatternSegment::AnyDepth);
    let right_any = right.get(j) == Some(&PatternSegment::AnyDepth);
    if left_any
        && (sequences_overlap(left, right, i + 1, j, seen)
            || (j < right.len() && sequences_overlap(left, right, i, j + 1, seen)))
    {
        return true;
    }
    if right_any
        && (sequences_overlap(left, right, i, j + 1, seen)
            || (i < left.len() && sequences_overlap(left, right, i + 1, j, seen)))
    {
        return true;
    }
    if let (Some(PatternSegment::Glob(a)), Some(PatternSegment::Glob(b))) =
        (left.get(i), right.get(j))
    {
        return globs_overlap(a, b) && sequences_overlap(left, right, i + 1, j + 1, seen);
    }
    false
}

/// Whether some non-empty segment matches both single-segment globs. Two
/// globs that share only the empty string consist only of `*` and so share
/// every name.
fn globs_overlap(left: &str, right: &str) -> bool {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut seen = std::collections::HashSet::new();
    chars_overlap(&left, &right, 0, 0, &mut seen)
}

fn chars_overlap(
    left: &[char],
    right: &[char],
    i: usize,
    j: usize,
    seen: &mut std::collections::HashSet<(usize, usize)>,
) -> bool {
    if !seen.insert((i, j)) {
        return false;
    }
    if i == left.len() && j == right.len() {
        return true;
    }
    let left_star = left.get(i) == Some(&'*');
    let right_star = right.get(j) == Some(&'*');
    if left_star
        && (chars_overlap(left, right, i + 1, j, seen)
            || (j < right.len() && chars_overlap(left, right, i, j + 1, seen)))
    {
        return true;
    }
    if right_star
        && (chars_overlap(left, right, i, j + 1, seen)
            || (i < left.len() && chars_overlap(left, right, i + 1, j, seen)))
    {
        return true;
    }
    match (left.get(i), right.get(j)) {
        (Some(a), Some(b)) if *a != '*' && *b != '*' => {
            a == b && chars_overlap(left, right, i + 1, j + 1, seen)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
