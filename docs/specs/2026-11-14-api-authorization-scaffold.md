# API authorization scaffold: decisions and limits

Status: approved 2026-11-14, implemented in `crates/http-server/src/authorization.rs` and `crates/http-server/src/authorization/operations.rs`. The caller model for users is in [servers and connectors](../manual/servers-and-connectors.md#listener), and the `403 forbidden` response is in the [HTTP API reference](../manual/http-api.md). This note keeps the decisions and the limits of this step.

## Threat-model decision

A holder of `OTTO_SERVER_TOKEN`, or any process that can open the Unix socket, is equivalent to the Otto host account. Every caller that can authenticate is the owner (`Principal::Owner`), including `otto acp --attach`, which reaches the server through the socket router. `Principal::Client { name }` exists so the deny path is testable and for later per-client permissions. No transport produces it.

## Design decisions

- Every API operation passes one function, `authorize(principal, operation, path_params)`, before its handler runs. The policy is minimal: the owner may do everything, any other principal is denied. Observable behavior for existing clients does not change.
- Coverage is enforced by construction, not by a hand-written list. A route is added through `OperationRoutes::add`, which requires an `OperationId`. The middleware `authorize_operation` answers `500 unregistered_operation` for a matched route that no operation uses, so a route added outside the builder fails closed. A unit test checks that the registered operations and `OperationId::ALL` are the same set.
- The check runs after the token gate and before the handler's extractors. A denied request therefore gets `403 forbidden` whatever its body, and a handler's `400` validation errors are reachable only by an allowed principal. A denial is logged as `authorization_denied` with `operation`, `principal`, `reason` and `request_id`, and every `http_request` log line carries a `principal` field.
- The scheduled-delivery worker of an ACP attach connection reads the schedule store directly instead of using the router. It calls `authorize` for `ScheduleClaim` and `ScheduleDelivered` with the connection's principal, and a connection that is refused gets no delivery worker (`delivery_authorized` in `crates/acp/src/schedule.rs`).

## Not covered by this step

- Model tool calls inside a session (`write`, bash, MCP) and runs that start without a request (schedules, timers, sub-agents). They are not authorized by the principal, which is not stored on sessions or on those records.
- Targets named in a request body (`POST /v1/sessions` with `resume`, `POST` and `DELETE /v1/workspaces`, `POST /v1/schedule/claim`). `authorize` receives path parameters only.
- Configuring non-owner principals, per-principal tokens, scopes, session ownership records and OIDC.
- Transport encryption.
