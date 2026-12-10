# runtime-contracts — durable tasks slice (2026-12-10)

## Shipped

- Migration 12 tables already present
- `src/runtime/store/v4_tasks.rs` create / page / cancel / pause / resume / retry / recover
- Daemon `SERVED` includes `ReadTasks` + `WriteTasks`; dispatch routes List/Create/Read/Cancel/Retry/Pause/Resume
- Focused tests: `runtime::store::v4::tasks::tests::*` (5), `daemon::runtime_v4::tests::*` (4)

## Still open for requirement `complete`

- Durable automations, actions, task events stores
- Typed client methods + daemon integration suite `tests/daemon_v4_admin.rs`
- v3 `PollEvents` watermarks
- Claim registry rows for v4 task/automation authority and v3 polling

Requirement stays `in_progress`.
