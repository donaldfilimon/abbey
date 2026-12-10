# Remaining OB / sibling queue after Class A

Honest frontier: Abbey is **not** complete until these close. Class A lanes stop here.

## Class A PRs (agent-doable frontier)

| Lane | PR | Branch |
|---|---|---|
| PR0 re-baseline | #111 (merged) | — |
| PR1 correctness | #112 | `cursor/abbey-class-a-pr1-correctness-b2e3` |
| PR2 runtime-contracts | #113 | `cursor/abbey-class-a-pr2-authority-b2e3` |
| PR2b federation/shell | #114 | `cursor/abbey-class-a-pr2b-federation-b2e3` |
| PR5 desktop admin | #115 | `cursor/abbey-class-a-pr5-desktop-b2e3` |
| PR6 models harnesses | #116 | `cursor/abbey-class-a-pr6-models-b2e3` |
| PR3 MCP conformance | #117 | `cursor/abbey-class-a-pr3-mcp-b2e3` |
| PR4 platforms | #118 | `cursor/abbey-class-a-pr4-platforms-b2e3` |

`runtime-contracts` stays **in_progress** until Task 10 claim promotion with fresh reviewer/bugbot evidence on #113. No Current claim promotion from a green local gate alone.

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
