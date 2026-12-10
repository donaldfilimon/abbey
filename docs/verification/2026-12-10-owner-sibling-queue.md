# Remaining OB / sibling queue after Class A

Honest frontier: Abbey is **not** complete until these close. Class A in-repo lanes are merged; remaining work is OB/S only.

Main tip at Class A frontier close: `ea23abb` (America/New_York: 2026-12-10 ~09:44).

## Class A PRs (agent-doable frontier) — merged

| Lane | PR | Notes |
|---|---|---|
| PR0 re-baseline | #111 | merged |
| PR1 correctness | #112 | merged (+ capture deadline) |
| PR2 runtime-contracts | #113 | merged |
| PR2b federation/shell | #114 | merged (restack) |
| PR5 desktop admin | #115 | merged |
| PR6 models harnesses | #116 | merged (+ seed TEXT follow-up) |
| PR3 MCP conformance | #117 | merged |
| PR4 platforms | #118 | merged |
| Owner-queue receipts | #119 | merged |
| MCP SSE/stdio Codex | #120 | merged (orphaned by #117 tip) |
| v4 tasks Codex | #121 | watermark / recover / replay / profile |
| Edition mutex Codex | #122 | shared `MODEL_STORE_ENV_LOCK` |

`runtime-contracts` stays **in_progress** until Task 10 claim promotion with fresh reviewer/bugbot evidence. No Current claim promotion from a green local gate alone. No “Abbey complete” claim.

## Donald / host

| ID | Topic |
|---|---|
| OB-1…4, OB-7 | Notarised macOS desktop release |
| OB-5 | Accessibility-enabled native controls proof |
| OB-6 | macOS ARM64 self-hosted runner / `macos-ci` |
| OB-8 | Linux ARM64 runner + Ubuntu package journey |
| OB-9 | Native Windows 11 ARM (probe + foundation + packages; `5be3d25` unreachable on origin) |
| OB-10 | Signed privileged helpers / unrestricted personal-edition flag |
| OB-11 | Three-VM shared-compute live proof |
| OB-12…14 | Production model licence, base, host |
| OB-15 | Real adapter training run / held-out eval |
| OB-16 | Neural media native proof |
| OB-17 | Accelerator non-Apple / runtime promotion |
| OB-18 | Consented capture + live guild validation |
| OB-19 | Independent final closure review |
| _(gap)_ | Physical federation (see `2026-12-10-owner-block-gap.md`) |

## Sibling (see `2026-12-10-sibling-requests.md`)

corpus-patterns · corpus-command · model-request-validation elapsed duration · production-model loader · production-adapters trainer · abi-worker protocol · owned-tool-host runtime · GLib advisory path

## Publication

CI-pinned ABI/WDBX revisions must remain fetchable by CI jobs (already present on public remotes at re-baseline time for `63d2bc0` / `612d357`).
