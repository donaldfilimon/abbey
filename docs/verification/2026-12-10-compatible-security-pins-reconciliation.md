# Compatible security pins reconciliation (2026-12-10)

Plan Task 9. **Donald approval to tick the plan checkboxes is still required**;
this receipt only records lockfile and scan evidence on the current revision.
The Class A plan file itself is not edited.

## Pin landing commits

| Repo | Evidence |
|---|---|
| Abbey `Cargo.lock` Tokio `1.54.1` | `git log -S'version = "1.54.1"' -- Cargo.lock` → `8e266b7 fix: pin patched Tokio and ctutils dependencies` |
| Abbey `Cargo.lock` ctutils `0.4.4` | same commit |
| WDBX `Cargo.lock` ctutils `0.4.4` | `612d357 docs: record reviewed preservation continuation and release blockers` (lock already at 0.4.4 on the pinned sibling) |

## Current revision lock blocks

| Package | Abbey | WDBX (`../wdbx`) |
|---|---|---|
| tokio | `1.54.1` | (not re-scanned here as Abbey gate) |
| ctutils | `0.4.4` | `0.4.4` |

`./tools/cargo.sh metadata --locked --format-version 1` → exit 0.

## Prior qualification

`docs/verification/2026-10-26-dependency-security-qualification.md` already
records Tokio 1.54.1 / ctutils 0.4.4 on the reviewed cohort (`:44-50`).

## Scanner note

`cargo-audit` 0.23.0 was installed for this lane. Policy scan output:
`docs/verification/2026-12-10-platforms-class-a/dep-scan.log`.

- Scoped exceptions unchanged: RUSTSEC-2025-0141 (bincode), RUSTSEC-2024-0436 (paste).
- Target advisories RUSTSEC-2026-0384 (Tokio Interval) and RUSTSEC-2026-0385
  (ctutils) are **absent** from the scan output on this revision.
- Newer unrelated advisories appear in the same log; they are outside the
  compatible-pins packet and are not waived here.

## Donald step remaining

Approve ticking the six boxes in
`docs/plans/2026-10-25-compatible-security-pins.md` against this receipt.
No claim promotion from this file alone.
