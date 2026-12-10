# Desktop chat/product flow inventory (Task 11)

**Date:** 2026-12-10 (America/New_York)
**Sources:** `desktop/README.md` Views section; `desktop/tests/`;
`desktop/src/conversations/`.

| Flow | Status | Evidence / notes |
|---|---|---|
| Edition-matched onboarding / daemon startup | shipped (partial) | Doctor + connection banner; live scratch daemon in `desktop/check.sh` |
| Credentials outside WebView IPC | shipped | Bearer only via env/file/service; never WebView |
| Provider/workspace/profile configuration | missing / blocked-on-authority | No desktop profile editor; v4 permission put still unserved |
| Durable multi-turn streamed chat | shipped | `conversation-*.test.ts`, Workspace submit/content |
| Attachments | blocked-on-authority | No media attach command on desktop bridge |
| Search conversations | shipped | History search + `app_conversations_search` |
| Pin / unpin | shipped | Workspace pin button + `app_conversation_update` |
| Unarchive | shipped | Workspace unarchive when archived + update patch |
| Export transcript | missing | README: full export unavailable; no TDD cycle this PR (needs export command honesty) |
| Explicit retry | shipped | `conversation-retry.test.ts` |
| Exact Stop recovery | shipped | `conversation-stop.test.ts` |
| Memory curation | partial | Read/search shipped; obsolete not registered |
| Models / roles / permissions | partial | Models lifecycle shipped; roles/permissions UI blocked |
| Diagnostics | shipped | Doctor + system integration panel |
| Backup / restore / retention | missing | No desktop surface |
| Services / notifications | missing | Report-only host facts; no notification bus |
| Native menus / window state | shipped (macOS menu) | Menu acceptance opt-in; window state basic |
| Accessibility | partial | Drivers wired opt-in; live AX proof is OB-5 / Donald |
| Bounded history | shipped | 256 summaries/messages bound in controller |
| Tasks / Automations / Approvals | wired (grant-gated) | This PR; live only when v4 admin grants exist |
| Training / Cluster | unavailable (honest) | `unavailable-surface.test.tsx` pins no grant flip |

Items that need no new daemon authority and remain missing (export, backup,
notifications) stay enumerated here; export is the next candidate TDD cycle
after this wiring lands. No desktop claim promotion in this PR.
