# MCP protocol revision decision (2026-12-10)

Plan: `docs/plans/2026-10-27-abbey-authority-tools-plan.md` Task 11.

## Assumed Branch K (keep `2025-06-18`)

**Decision (assumed Branch K, pending explicit owner confirmation):** keep the
served MCP protocol revision at **`2025-06-18`** (also negotiating
`2025-03-26` and `2024-11-05`). Do **not** adopt the newer
`2026-07-28` stateless lifecycle in this Class A slice.

Owner: Donald. This note records the working assumption for Tasks 12–14 when an
explicit keep/adopt reply is not yet on the thread. If Donald later chooses
Branch N, add Task 12a (new lifecycle behind negotiation plus
`classic_clients_still_negotiate_2025_06_18`) before treating the newer
revision as served.

## Spec consulted

- Spec version: **MCP `2025-06-18`**
- Transports:
  https://modelcontextprotocol.io/specification/2025-06-18/basic/transports
- Cancellation:
  https://modelcontextprotocol.io/specification/2025-06-18/basic/utilities/cancellation
- Schema reference:
  https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/schema/2025-06-18/schema.ts

## Consequences for Tasks 12–14

- Cooperative cancellation and bounded resumable SSE streaming target
  `2025-06-18` Streamable HTTP + `notifications/cancelled`.
- `resources` / `prompts` / `tasks` are advertised only when exact read-only
  handlers are registered; empty registries stay off the capability object.
- Non-loopback bind, TLS, and OAuth 2.1/PKCE/resource indicators remain
  unavailable (Task 14).
