# Desktop task creation decision (Task 9)

**Date:** 2026-12-10 (America/New_York)
**Branch:** `cursor/abbey-class-a-pr5-desktop-b2e3`

## Decision

**Withhold `v4_create_task` from the desktop** until Donald reviews whether the
window may originate delegated work under a route/profile/budget snapshot.

## What ships instead

- List / read / events / cancel / retry over durable v4 task authority when
  `ReadTasks` / `WriteTasks` are granted.
- No create composer, no create command in `generate_handler!` / `COMMANDS`.
- Typed client `create_task` exists for CLI/daemon consumers but is unused by
  the desktop invoke surface.

## Owner step remaining

Donald: allow or refuse desktop-originated create. If allowed, add TDD for
`v4_create_task` with explicit route/profile/budget confirmation before
enabling the command.
