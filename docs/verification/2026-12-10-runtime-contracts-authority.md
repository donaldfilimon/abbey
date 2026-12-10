# Runtime-contracts Class A evidence (2026-12-10)

## Scope
Authority-tools Tasks 3–9 Class A: durable v4 tasks/automations/actions/events,
typed client admin methods, SERVED widening, and v3 PollEvents watermarks.

## Store
- `src/runtime/store/v4_tasks.rs` (+ tests) — immutable snapshots, watermarked pages, interrupt recovery
- `src/runtime/store/v4_automations.rs` (+ tests) — upsert/toggle/reserve via schedule catch-up
- `src/runtime/store/v4_actions.rs` (+ tests) — decision binding, conflict, revocation
- `src/runtime/store/v4_events.rs` (+ tests) — watermarked task-event pages
- `src/runtime/migration_13_v3_poll_events.sql` — durable v3 poll cursor (`CURRENT_SCHEMA_VERSION = 13`)

## Daemon / client
- `src/daemon/runtime_v4.rs` SERVED includes tasks, automations, permissions, decide-actions;
  `served_v4_capabilities_have_no_refused_commands` asserts no `invalid_command` for served grants
- `src/daemon/client/v4/admin.rs` typed send-once admin methods; local grant stop
- `src/daemon/runtime_v3.rs` grants and serves `PollEvents` with query-bound watermarks

## Focused tests (this machine)
```
./tools/cargo.sh test --locked -p abbey --lib runtime::store::v4::
./tools/cargo.sh test --locked -p abbey --lib poll_events
./tools/cargo.sh test --locked -p abbey --lib served_v4_capabilities
./tools/cargo.sh test --locked -p abbey --lib admin_calls
```

## Ledger
`runtime-contracts` remains `in_progress` until PR review/bugbot named evidence lands
for Task 10 claim promotion. Do not treat green local tests alone as Current.

## Stop gates
- Task 11 MCP revision Donald decision (parked as Branch K assumption elsewhere)
- Task 15+ owned-tool-host ABI sibling
- Claim promotion / `completion.json` → `complete` awaits fresh reviewer evidence on the PR
