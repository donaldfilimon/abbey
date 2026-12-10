# Strict dependency-audit decision gate (2026-12-10)

Plan Task 10 Step 1. **Donald chooses** per advisory; this file only records
options and current evidence. Native host acceptance (Step 5) is OB/Donald.

## Advisories still denied without ignores

From `docs/verification/2026-10-26-dependency-security-qualification.md:72`
and `tools/security/run-dep-scan.sh` scoped exceptions:

| Advisory | Package | Arrival path | Options |
|---|---|---|---|
| RUSTSEC-2025-0141 | bincode | `syntect` compiled syntax/theme data | (a) upstream/syntect feature without bincode; (b) keep scoped reviewed exception and treat strict audit as failed-by-design |
| RUSTSEC-2024-0436 | paste | ABI Candle/tokenizers graph | (a) ABI graph change = sibling request; (b) keep scoped reviewed exception |

## Recommendation for Class A (no Donald decision yet)

Leave both exceptions scoped exactly as today. Do **not** widen
`tools/security/run-dep-scan.sh` ignores. Do not mark
`consumer_strict_dependency_audit` passed.

## GLib RUSTSEC-2024-0429 (Step 3)

`python3 tools/security/check_gtk_vendor.py` → exit 0 on this revision
(local two-line backport in `vendor/glib-0.18.5` verified). Upstream GTK4/Tauri
graph change remains open with owner; not Abbey Class A.

## License / secret scan (Step 4)

Re-use prior inventory tooling paths under
`docs/verification/2026-10-22-completion-recovery/` as the historical
baseline. Fresh revision-scoped license/secret receipts, when produced on
this branch, land beside this file. Native updater/install acceptance stays
blocked on OB hosts.
