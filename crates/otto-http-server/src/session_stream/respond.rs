//! Responses of the session stream routes.

use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use otto_session::event_log::Offset;

use super::fetch::{Failure, Fetched, Tail};
use crate::{Server, error_response, internal_error, not_found};

pub(super) const STREAM_NEXT_OFFSET: HeaderName = HeaderName::from_static("stream-next-offset");
pub(super) const STREAM_UP_TO_DATE: HeaderName = HeaderName::from_static("stream-up-to-date");
pub(super) const STREAM_CURSOR: HeaderName = HeaderName::from_static("stream-cursor");
pub(super) const STREAM_CLOSED: HeaderName = HeaderName::from_static("stream-closed");
const CONTENT_TYPE_OPTIONS: HeaderName = HeaderName::from_static("x-content-type-options");

/// Adds the headers every response of the stream routes carries. The events
/// are the user's data, so no cache may keep them.
pub(super) fn guarded(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

/// A header value from `text`, which holds only ASCII identifiers, digits and
/// the characters `"`, `:` and `_`. An unusable value becomes empty.
fn value(text: &str) -> HeaderValue {
    HeaderValue::from_str(text).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// The records as a JSON array: the records of `bytes`, each followed by
/// `\n`, joined by commas. The records are not parsed again.
pub(super) fn json_array(bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 2);
    body.push(b'[');
    let mut first = true;
    for record in bytes.split(|byte| *byte == b'\n').filter(|r| !r.is_empty()) {
        if !first {
            body.push(b',');
        }
        first = false;
        body.extend_from_slice(record);
    }
    body.push(b']');
    body
}

/// The validator of a response: the session, where it began and where it
/// ended, and `:c` when the response closes the stream. A range read before
/// and after the closure therefore has two validators, and a `304` cannot
/// hide the closure.
pub(super) fn etag(session_id: &str, fetched: &Fetched) -> String {
    let closed = match fetched.tail {
        Tail::Open => "",
        Tail::Closed => ":c",
    };
    format!(
        "\"{session_id}:{}:{}{closed}\"",
        fetched.start, fetched.chunk.next
    )
}

/// True when `If-None-Match` lists `etag`, weak or strong.
pub(super) fn matches_etag(if_none_match: &str, etag: &str) -> bool {
    if_none_match
        .split(',')
        .map(|candidate| candidate.trim().trim_start_matches("W/"))
        .any(|candidate| candidate == etag)
}

/// `200` with the records read. `etag` is absent for `offset=now`; `cursor`
/// is present on the live modes and omitted when the response closes the
/// stream.
pub(super) fn data(fetched: &Fetched, etag: Option<&str>, cursor: Option<u64>) -> Response {
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(STREAM_NEXT_OFFSET, value(&fetched.chunk.next.to_string()));
    if fetched.chunk.up_to_date {
        response = response.header(STREAM_UP_TO_DATE, "true");
    }
    if let Some(etag) = etag {
        response = response.header(header::ETAG, value(etag));
    }
    match (fetched.tail, cursor) {
        (Tail::Closed, _) => response = response.header(STREAM_CLOSED, "true"),
        (Tail::Open, Some(cursor)) => {
            response = response.header(STREAM_CURSOR, value(&cursor.to_string()));
        }
        (Tail::Open, None) => {}
    }
    response
        .body(Body::from(json_array(&fetched.chunk.bytes)))
        .expect("static header values")
}

/// `304` for a request whose `If-None-Match` names the current validator.
pub(super) fn not_modified(etag: &str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, value(etag))
        .body(Body::empty())
        .expect("static header values")
}

/// `204` for a long-poll that found no data before its timeout, or at the end
/// of a closed stream (no cursor, and `Stream-Closed`).
pub(super) fn no_data(next: Offset, tail: Tail, cursor: u64) -> Response {
    let response = Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(STREAM_NEXT_OFFSET, value(&next.to_string()))
        .header(STREAM_UP_TO_DATE, "true");
    match tail {
        Tail::Closed => response.header(STREAM_CLOSED, "true"),
        Tail::Open => response.header(STREAM_CURSOR, value(&cursor.to_string())),
    }
    .body(Body::empty())
    .expect("static header values")
}

/// The answer of `HEAD`.
pub(super) fn metadata(end: Offset, tail: Tail) -> Response {
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(STREAM_NEXT_OFFSET, value(&end.to_string()));
    match tail {
        Tail::Closed => response.header(STREAM_CLOSED, "true"),
        Tail::Open => response,
    }
    .body(Body::empty())
    .expect("static header values")
}

/// The error response for `failure`, logging an internal failure first.
pub(super) fn failure(server: &Server, session_id: &str, failure: &Failure) -> Response {
    failure.log(&server.log, session_id);
    match failure {
        Failure::NotFound => not_found("turn not found"),
        Failure::InvalidOffset => error_response(
            StatusCode::BAD_REQUEST,
            "invalid_offset",
            "the offset is not a position in this stream",
        ),
        Failure::Expired => error_response(
            StatusCode::GONE,
            "offset_expired",
            "the offset is in events that are no longer retained",
        ),
        Failure::Internal { .. } => internal_error(&server.log, "session event log failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_joined_without_being_parsed() {
        assert_eq!(json_array(b""), b"[]");
        assert_eq!(json_array(b"{\"a\":1}\n"), b"[{\"a\":1}]");
        assert_eq!(
            json_array(b"{\"a\":1}\n{\"b\":\"x,y\"}\n"),
            b"[{\"a\":1},{\"b\":\"x,y\"}]"
        );
    }

    #[test]
    fn if_none_match_accepts_a_list_and_weak_validators() {
        let tag = "\"s:1:2\"";
        assert!(matches_etag(tag, tag));
        assert!(matches_etag("\"other\", \"s:1:2\"", tag));
        assert!(matches_etag("W/\"s:1:2\"", tag));
        assert!(!matches_etag("\"other\"", tag));
        assert!(!matches_etag("", tag));
    }
}
