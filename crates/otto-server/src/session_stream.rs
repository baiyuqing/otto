//! The session's event log as a stream of JSON messages:
//! `GET` and `HEAD /v1/streams/sessions/{id}`, and one turn's segment of it:
//! `GET` and `HEAD /v1/streams/sessions/{id}/turns/{turn_id}`.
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
//! A turn stream reads one segment ([`Scope::Turn`]) and is closed once the
//! segment is ended, which no append can undo: a response that reaches the end
//! of an ended segment carries [`Tail::Closed`]. Closure is a property of the
//! read result ([`fetch::Fetched::tail`]), set only by the turn scope. A
//! request for the stream of a turn that has no segment yet waits for it, at
//! most [`StreamLimits::segment_wait`], while the turn can still create one
//! ([`SegmentOutlook`]).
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
use tokio::sync::watch;
use tokio::time::Instant;

use self::cursor::{stream_cursor, unix_seconds_now};
use self::fetch::{Failure, Fetched, Scope, Tail, fetch};
use self::query::{Mode, QueryError, Start, StreamQuery};
use crate::session_event_log::{SessionEventLog, StreamLimits};
use crate::status::StreamClient;
use crate::turn::{self, SegmentOutlook};
use crate::{OpenSession, Server, bad_request, error_response, not_found};

/// What a request names.
#[derive(Clone, Copy)]
enum Target<'a> {
    /// The whole event log of the session.
    Session,
    /// The segment of this turn.
    Turn(&'a str),
}

/// The open session, or the response that refuses the request: `404` for an
/// unknown session and for one without an event log.
async fn session_of(server: &Arc<Server>, id: &str) -> Result<Arc<OpenSession>, Box<Response>> {
    let Some(session) = server.session_for_route(id).await else {
        return Err(Box::new(not_found("session not found")));
    };
    if !session.events.persists() {
        return Err(Box::new(not_found("the session has no event log")));
    }
    Ok(session)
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

/// The log a request reads, what of it, and a subscription to its appends
/// that was made before anything was looked up or read.
struct Resolved {
    events: Arc<SessionEventLog>,
    scope: Scope,
    appended: watch::Receiver<u64>,
}

async fn resolve(
    server: &Arc<Server>,
    id: &str,
    target: Target<'_>,
) -> Result<Resolved, Box<Response>> {
    let session = session_of(server, id).await?;
    let events = Arc::clone(&session.events);
    let appended = events.subscribe_appends();
    let scope = match target {
        Target::Session => Scope::Session,
        Target::Turn(turn_id) => {
            match segment_of_turn(server, &session, turn_id, appended.clone()).await {
                Ok(segment) => Scope::Turn { segment },
                Err(failure) => return Err(Box::new(respond::failure(server, id, &failure))),
            }
        }
    };
    Ok(Resolved {
        events,
        scope,
        appended,
    })
}

/// The segment of `turn_id`. A turn that is queued or running and has not
/// created its segment yet is waited for, up to [`StreamLimits::segment_wait`]:
/// the writer thread creates the segment, and its first append wakes this
/// wait through the session's append notification; a turn whose outlook
/// becomes [`SegmentOutlook::None`] ends the wait through the turn's own
/// version. The id is checked before it reaches the log.
async fn segment_of_turn(
    server: &Arc<Server>,
    session: &Arc<OpenSession>,
    turn_id: &str,
    mut appended: watch::Receiver<u64>,
) -> Result<u64, Failure> {
    if !turn::is_turn_id(turn_id) {
        return Err(Failure::NotFound);
    }
    let events = &session.events;
    let Some(turn) = session.find_turn(turn_id) else {
        return fetch::segment_of(events, turn_id)
            .await?
            .ok_or(Failure::NotFound);
    };
    let mut changed = turn.subscribe();
    let deadline = Instant::now() + events.stream_limits().segment_wait;
    loop {
        if let Some(segment) = fetch::segment_of(events, turn_id).await? {
            return Ok(segment);
        }
        if turn.segment_outlook() == SegmentOutlook::None {
            // The writer may have created the segment between the lookup
            // above and the outlook query.
            return fetch::segment_of(events, turn_id)
                .await?
                .ok_or(Failure::NotFound);
        }
        tokio::select! {
            result = appended.changed() => {
                if result.is_err() {
                    return Err(Failure::NotFound);
                }
            }
            result = changed.changed() => {
                if result.is_err() {
                    return Err(Failure::NotFound);
                }
            }
            () = tokio::time::sleep_until(deadline) => return Err(Failure::NotFound),
            () = server.cancel.cancelled() => return Err(Failure::NotFound),
        }
    }
}

/// `GET /v1/streams/sessions/{id}`.
pub(super) async fn read(
    State(server): State<Arc<Server>>,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Response {
    let target = Target::Session;
    respond::guarded(read_inner(&server, &id, target, raw.as_deref(), &headers).await)
}

/// `GET /v1/streams/sessions/{id}/turns/{turn_id}`.
pub(super) async fn turn_read(
    State(server): State<Arc<Server>>,
    Path((id, turn_id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Response {
    let target = Target::Turn(&turn_id);
    respond::guarded(read_inner(&server, &id, target, raw.as_deref(), &headers).await)
}

async fn read_inner(
    server: &Arc<Server>,
    id: &str,
    target: Target<'_>,
    raw: Option<&str>,
    headers: &HeaderMap,
) -> Response {
    let Resolved {
        events,
        scope,
        appended,
    } = match resolve(server, id, target).await {
        Ok(resolved) => resolved,
        Err(response) => return *response,
    };
    let query = match StreamQuery::parse(raw) {
        Ok(query) => query,
        Err(error) => return query_error(&error),
    };
    let limits = events.stream_limits();
    let first = match fetch(&events, scope, query.start, limits.max_read_bytes).await {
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
                scope,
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
                scope,
                cancel: server.cancel.clone(),
                max_read_bytes: limits.max_read_bytes,
                appended,
                deadline: Instant::now() + limits.sse_lifetime,
                _client: StreamClient::new(&server.metrics),
            };
            sse::response(connection, first)
        }
    }
}

/// `HEAD /v1/streams/sessions/{id}`.
pub(super) async fn head(State(server): State<Arc<Server>>, Path(id): Path<String>) -> Response {
    respond::guarded(head_inner(&server, &id, Target::Session).await)
}

/// `HEAD /v1/streams/sessions/{id}/turns/{turn_id}`.
pub(super) async fn turn_head(
    State(server): State<Arc<Server>>,
    Path((id, turn_id)): Path<(String, String)>,
) -> Response {
    respond::guarded(head_inner(&server, &id, Target::Turn(&turn_id)).await)
}

async fn head_inner(server: &Arc<Server>, id: &str, target: Target<'_>) -> Response {
    let resolved = match resolve(server, id, target).await {
        Ok(resolved) => resolved,
        Err(response) => return *response,
    };
    match fetch::end(&resolved.events, resolved.scope).await {
        Ok((end, tail)) => respond::metadata(end, tail),
        Err(error) => respond::failure(server, id, &error),
    }
}

/// One long-poll request.
struct LongPoll<'a> {
    server: &'a Arc<Server>,
    events: &'a Arc<SessionEventLog>,
    scope: Scope,
    session_id: &'a str,
    limits: StreamLimits,
    with_etag: bool,
    /// The request's `cursor` parameter.
    cursor: Option<&'a str>,
}

impl LongPoll<'_> {
    /// Answers with `first` when it holds records. At the end of a closed
    /// stream it answers `204` with the closure signal at once. Otherwise it
    /// waits for an append, the timeout or the server's shutdown, reads again
    /// after each append, and answers `204` when no records came.
    async fn run(&self, first: Fetched, mut appended: watch::Receiver<u64>) -> Response {
        let deadline = Instant::now() + self.limits.long_poll_timeout;
        let mut latest = first;
        loop {
            if latest.chunk.records > 0 {
                return self.data(&latest);
            }
            if latest.tail == Tail::Closed {
                break;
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
            let read = fetch(self.events, self.scope, from, self.limits.max_read_bytes).await;
            latest = match read {
                Ok(fetched) => fetched,
                Err(error) => return respond::failure(self.server, self.session_id, &error),
            };
        }
        respond::no_data(latest.chunk.next, latest.tail, self.response_cursor())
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
