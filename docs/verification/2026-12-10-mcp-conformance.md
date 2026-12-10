# MCP server conformance evidence (2026-12-10)

Plan: `docs/plans/2026-10-27-abbey-authority-tools-plan.md` Tasks 11–14.
Protocol pin: Branch K keep `2025-06-18` (assumed pending owner confirmation) —
see `docs/verification/2026-12-10-mcp-revision.md`.

## Acceptance mapping

1. **Pin and validate the served revision; lifecycle, cancel, bounded streaming**
   - Pin: `LATEST_PROTOCOL_VERSION = 2025-06-18` with classic negotiation of
     `2025-03-26` / `2024-11-05`.
   - Cooperative cancel: `notifications/cancelled` trips a shared
     `CancelBoard`; in-flight `tools/call` returns HTTP 202 with an empty body
     and no JSON-RPC result.
   - Bounded SSE: `GET /mcp` with `Accept: text/event-stream` resumes via
     `Last-Event-ID` within `MAX_SSE_BUFFER_EVENTS` (32); overflow disconnects
     slow consumers.

2. **Advertise resources/prompts/tasks only for registered read-only handlers**
   - Shipped `SAFE_RESOURCES` advertises `resources`; empty `SAFE_PROMPTS` /
     `SAFE_TASKS` stay off the capability object and return `-32601`.
   - `shell.exec` never appears in tools or resources (default and
     personal-edition cohorts).

3. **Non-loopback / TLS / OAuth remain unavailable**
   - Non-loopback `--host` is still a hard startup error.
   - No `WWW-Authenticate`, no TLS listener, no OAuth/PKCE/resource-indicator
     surface. The third acceptance bullet is satisfied by **remaining
     unavailable** pending a separately reviewed design.

## Automated refs

```text
./tools/cargo.sh test --locked --test mcp_conformance
./tools/cargo.sh test --locked --test mcp_http
./tools/cargo.sh test --locked --lib mcp_host
```

Primary test ids:

- `tests/mcp_conformance.rs::notifications_cancelled_stops_an_in_flight_request`
- `tests/mcp_conformance.rs::get_stream_resumes_from_last_event_id_within_bounds`
- `tests/mcp_conformance.rs::a_slow_consumer_is_disconnected_at_the_buffer_ceiling`
- `tests/mcp_conformance.rs::a_stale_or_cross_client_session_is_refused`
- `tests/mcp_conformance.rs::capabilities_list_resources_only_when_a_read_only_handler_is_registered`
- `tests/mcp_conformance.rs::an_unregistered_prompt_is_never_advertised`
- `tests/mcp_conformance.rs::served_mcp_never_lists_shell_exec_in_any_edition`
- `tests/mcp_http.rs::the_transport_refuses_what_it_does_not_implement`
- `tests/mcp_http.rs::a_non_loopback_bind_fails_at_startup_instead_of_listening`

## Stop gate

Task 15 (`owned-tool-host` ABI decision) is **not** closed by this evidence.
