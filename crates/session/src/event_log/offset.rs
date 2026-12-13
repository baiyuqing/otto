//! The position of a record in the event log.

use std::fmt;
use std::str::FromStr;

/// The segment number and the byte position of the next record in that
/// segment. The text form is `<segment>_<position>`, each as 16 decimal
/// digits with leading zeros, so comparing two offsets as strings gives the
/// same order as comparing them as `(segment, position)`.
///
/// A value above 9 999 999 999 999 999 in either field has no 16-digit form;
/// the event log never produces one (a segment holds at most 256 MiB).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Offset {
    pub segment: u64,
    pub position: u64,
}

impl Offset {
    pub const fn new(segment: u64, position: u64) -> Self {
        Self { segment, position }
    }
}

impl fmt::Display for Offset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:016}_{:016}", self.segment, self.position)
    }
}

/// Why a string is not an [`Offset`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OffsetParseError {
    #[error("an offset has 33 characters")]
    Length,
    #[error("an offset has one underscore after the 16-digit segment")]
    Separator,
    #[error("an offset holds only decimal digits besides the underscore")]
    NonDigit,
}

impl FromStr for Offset {
    type Err = OffsetParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = text.as_bytes();
        if bytes.len() != 33 {
            return Err(OffsetParseError::Length);
        }
        if bytes[16] != b'_' {
            return Err(OffsetParseError::Separator);
        }
        let digits = |part: &[u8]| -> Result<u64, OffsetParseError> {
            if !part.iter().all(u8::is_ascii_digit) {
                return Err(OffsetParseError::NonDigit);
            }
            // 16 digits are below 10^16, which fits in u64.
            Ok(part
                .iter()
                .fold(0u64, |value, digit| value * 10 + u64::from(digit - b'0')))
        };
        Ok(Self {
            segment: digits(&bytes[..16])?,
            position: digits(&bytes[17..])?,
        })
    }
}
