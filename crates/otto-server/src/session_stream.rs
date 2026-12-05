//! The session's event log as a stream of JSON messages:
//! `GET` and `HEAD /v1/streams/sessions/{id}`.
//!
//! The stream is the session's event log read through
//! [`otto_session::event_log::EventLog::read`]; each record is one message.
//! `offset` is the log's own offset, `-1` for the oldest retained one or `now`
//! for the tail. Three read modes, parsed once into [`Mode`]:
//!
//! - catch-up: one response with the records after the offset, at most
//!   [`StreamLimits::max_read_bytes`] of them;
//! - `live=long-poll`: the same response when records exist, else a wait for
//!   the next durable append, and `204` after
//!   [`StreamLimits::long_poll_timeout`];
//! - `live=sse`: see [`sse`].
//!
//! Waiting: the writer thread of every turn calls
//! [`SessionEventLog::notify_appended`] after `append` returned. A live
//! reader subscribes before its read, so an append between the read and the
//! wait still wakes it. A live reader holds the session's
//! [`SessionEventLog`] and not the open session: it does not keep the session
//! from being evicted. An evicted session is open again as a new
//! [`SessionEventLog`], whose appends do not wake a reader of the old one, so
//! such a reader ends its wait at its timeout and the client reads on from the
//! offset it was given. The wait also ends when the server shuts down.
//!
//! Blocking file I/O (`open`, `read`) runs on the blocking pool.

mod cursor;
mod fetch;
mod query;
mod respond;
mod sse;

use std::sync::Arc;

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use tokio::time::Instant;

use self::cursor::{stream_cursor, unix_seconds_now};
use self::fetch::{Fetched, fetch};
use self::query::{Mode, QueryError, Start, StreamQuery};
use crate::session_event_log::{SessionEventLog, StreamLimits};
use crate::status::StreamClient;
use crate::{Server, bad_request, error_response, not_found};

/// The session's event log, or the response that refuses the request: `404`
/// for an unknown session and for one without an event log.
async fn event_log_of(
    server: &Arc<Server>,
    id: &str,
) -> Result<Arc<SessionEventLog>, Box<Response>> {
    let Some(session) = server.session_for_route(id).await else {
        return Err(Box::new(not_found("session not found")));
    };
    if !session.events.persists() {
        return Err(Box::new(not_found("the session has no event log")));
    }
    Ok(Arc::clone(&session.events))
}

fn query_error(error: &QueryError) -> Response {
    match error {
        QueryError::BadRequest(message) => bad_request(message),
        QueryError::InvalidOffset => error_response(
            StatusCode::BAD_REQUEST,
            "invalid_offset",
            "the offset is not a position in this stream",
        ),
    }
}

/// `GET /v1/streams/sessions/{id}`.
pub(super) async fn read(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Response {
    respond::guarded(read_inner(&server, &id, raw.as_deref(), &headers).await)
}

async fn read_inner(
    server: &Arc<Server>,
    id: &str,
    raw: Option<&str>,
    headers: &HeaderMap,
) -> Response {
    let events = match event_log_of(server, id).await {
        Ok(events) => events,
        Err(response) => return *response,
    };
    let query = match StreamQuery::parse(raw) {
        Ok(query) => query,
        Err(error) => return query_error(&error),
    };
    let limits = events.stream_limits();
    // Subscribed before the first read: an append after the read wakes the wait.
    let appended = events.subscribe_appends();
    let first = match fetch(&events, query.start, limits.max_read_bytes).await {
        Ok(first) => first,
        Err(error) => return respond::failure(server, id, &error),
    };
    // `offset=now` names no stored range, so it has no validator.
    let with_etag = query.start != Start::Now;
    match query.mode {
        Mode::CatchUp => {
            let etag = with_etag.then(|| respond::etag(id, &first));
            let unchanged = etag.as_deref().is_some_and(|etag| {
                headers
                    .get(header::IF_NONE_MATCH)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| respond::matches_etag(value, etag))
            });
            match (unchanged, etag) {
                (true, Some(etag)) => respond::not_modified(&etag),
                (_, etag) => respond::data(&first, etag.as_deref(), None),
            }
        }
        Mode::LongPoll { cursor } => {
            let wait = LongPoll {
                server,
                events: &events,
                session_id: id,
                limits,
                with_etag,
                cursor: cursor.as_deref(),
            };
            wait.run(first, appended).await
        }
        Mode::Sse => {
            let connection = sse::Connection {
                events: Arc::clone(&events),
                log: Arc::clone(&server.log),
                session_id: id.to_string(),
                cancel: server.cancel.clone(),
                max_read_bytes: limits.max_read_bytes,
                appended,
                deadline: Instant::now() + limits.sse_lifetime,
                _client: StreamClient::new(&server.metrics),
            };
            sse::response(connection, first.chunk)
        }
    }
}

/// `HEAD /v1/streams/sessions/{id}`.
pub(super) async fn head(State(server): State<Arc<Server>>, Path(id): Path<String>) -> Response {
    let events = match event_log_of(&server, &id).await {
        Ok(events) => events,
        Err(response) => return respond::guarded(*response),
    };
    respond::guarded(match fetch::tail(&events).await {
        Ok(tail) => respond::metadata(tail),
        Err(error) => respond::failure(&server, &id, &error),
    })
}

/// One long-poll request.
struct LongPoll<'a> {
    server: &'a Arc<Server>,
    events: &'a Arc<SessionEventLog>,
    session_id: &'a str,
    limits: StreamLimits,
    with_etag: bool,
    /// The request's `cursor` parameter.
    cursor: Option<&'a str>,
}

impl LongPoll<'_> {
    /// Answers with `first` when it holds records. Otherwise waits for an
    /// append, the timeout or the server's shutdown, reading again after each
    /// append, and answers `204` when no records came.
    async fn run(
        &self,
        first: Fetched,
        mut appended: tokio::sync::watch::Receiver<u64>,
    ) -> Response {
        let deadline = Instant::now() + self.limits.long_poll_timeout;
        let mut latest = first;
        loop {
            if latest.chunk.records > 0 {
                return self.data(&latest);
            }
            tokio::select! {
                changed = appended.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                () = tokio::time::sleep_until(deadline) => break,
                () = self.server.cancel.cancelled() => break,
            }
            let from = Start::At(latest.chunk.next);
            latest = match fetch(self.events, from, self.limits.max_read_bytes).await {
                Ok(fetched) => fetched,
                Err(error) => return respond::failure(self.server, self.session_id, &error),
            };
        }
        respond::no_data(latest.chunk.next, self.response_cursor())
    }

    fn data(&self, fetched: &Fetched) -> Response {
        let etag = self
            .with_etag
            .then(|| respond::etag(self.session_id, fetched));
        respond::data(fetched, etag.as_deref(), Some(self.response_cursor()))
    }

    fn response_cursor(&self) -> u64 {
        stream_cursor(unix_seconds_now(), self.cursor)
    }
}
