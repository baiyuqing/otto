//! The query of the session stream routes, parsed once.

use otto_session::event_log::Offset;

/// Where a read starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Start {
    /// `offset` absent or `-1`: the oldest retained offset.
    Oldest,
    /// `offset=now`: the tail when the request is served.
    Now,
    At(Offset),
}

/// How the response is delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// No `live` parameter: one response with what is available.
    CatchUp,
    /// `live=long-poll`; `cursor` is the request's `cursor` parameter.
    LongPoll { cursor: Option<String> },
    /// `live=sse`.
    Sse,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct StreamQuery {
    pub(super) start: Start,
    pub(super) mode: Mode,
}

/// Why a query is refused.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum QueryError {
    /// `400 bad_request` with this message.
    BadRequest(&'static str),
    /// `400 invalid_offset`.
    InvalidOffset,
}

impl StreamQuery {
    /// Parses the raw query string. A repeated parameter takes its first
    /// value. `live` is checked before `offset`.
    pub(super) fn parse(raw: Option<&str>) -> Result<Self, QueryError> {
        let (mut offset, mut live, mut cursor) = (None, None, None);
        for (key, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
            let slot = match key.as_ref() {
                "offset" => &mut offset,
                "live" => &mut live,
                "cursor" => &mut cursor,
                _ => continue,
            };
            slot.get_or_insert_with(|| value.into_owned());
        }
        let mode = match live.as_deref() {
            None => Mode::CatchUp,
            Some("long-poll") => Mode::LongPoll { cursor },
            Some("sse") => Mode::Sse,
            Some(_) => return Err(QueryError::BadRequest("live must be long-poll or sse")),
        };
        if live.is_some() && offset.is_none() {
            return Err(QueryError::BadRequest("live requires offset"));
        }
        let start = match offset.as_deref() {
            None | Some("-1") => Start::Oldest,
            Some("now") => Start::Now,
            Some(text) => Start::At(text.parse().map_err(|_| QueryError::InvalidOffset)?),
        };
        Ok(Self { start, mode })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFFSET: &str = "0000000000000002_0000000000000010";

    fn parse(raw: &str) -> Result<StreamQuery, QueryError> {
        StreamQuery::parse(Some(raw))
    }

    #[test]
    fn a_missing_query_reads_from_the_oldest_offset() {
        let query = StreamQuery::parse(None).expect("query");
        assert_eq!((query.start, query.mode), (Start::Oldest, Mode::CatchUp));
        assert_eq!(parse("offset=-1").expect("query").start, Start::Oldest);
    }

    #[test]
    fn the_sentinels_and_an_offset_are_told_apart() {
        assert_eq!(parse("offset=now").expect("query").start, Start::Now);
        assert_eq!(
            parse(&format!("offset={OFFSET}")).expect("query").start,
            Start::At(Offset::new(2, 10))
        );
    }

    #[test]
    fn the_live_modes_need_an_offset_and_a_known_value() {
        assert_eq!(
            parse(&format!("offset={OFFSET}&live=long-poll&cursor=7")),
            Ok(StreamQuery {
                start: Start::At(Offset::new(2, 10)),
                mode: Mode::LongPoll {
                    cursor: Some("7".to_string())
                },
            })
        );
        assert_eq!(parse("offset=now&live=sse").expect("query").mode, Mode::Sse);
        assert!(matches!(parse("live=sse"), Err(QueryError::BadRequest(_))));
        assert!(matches!(
            parse("offset=now&live=x"),
            Err(QueryError::BadRequest(_))
        ));
    }

    #[test]
    fn a_malformed_offset_is_invalid() {
        for raw in ["offset=", "offset=abc", "offset=1_2", "offset=NOW"] {
            assert_eq!(parse(raw), Err(QueryError::InvalidOffset), "{raw}");
        }
    }
}
