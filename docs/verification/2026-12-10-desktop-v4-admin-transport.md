# Desktop v4 admin transport decision (Task 5)

**Date:** 2026-12-10 (America/New_York)
**Branch:** `cursor/abbey-class-a-pr5-desktop-b2e3`
**Decision:** **Branch S** — separately negotiated grant set.

## Evidence

- Conversation desktop path opens `negotiate_v4_schema2` with conversation-only
  caps (`desktop/src-tauri/src/backend/conversations.rs`).
- Schema 2 refuses non-conversation caps
  (`src/daemon/client/v4/schema_tests.rs::schema2_and_schema3_share_real_conversations_without_admin_authority`).
- Admin commands (`ListTasks`, automations, `DecideAction`, …) require
  `APP_SCHEMA_V4` (= 3) and `ReadTasks` / `WriteTasks` / `ReadAutomations` /
  `WriteAutomations` / `DecideActions`.
- Desktop therefore opens a distinct admin session via `negotiate_v4` in
  `desktop/src-tauri/src/backend/admin.rs` and never reuses the conversation
  session object.

## Live availability note

Daemon `SERVED` still omits admin capabilities
(`src/daemon/runtime_v4.rs` refuses those commands; negotiation returns an
empty grant set for them). Surfaces stay unavailable/withheld until
authority-tools Tasks 7–8 serve and grant them. Typed client methods and
desktop IPC are wired so they activate when grants appear.
