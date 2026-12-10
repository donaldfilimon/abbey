# retained-plan-reconciliation (2026-12-10 Class A)

Closes the four acceptance items for `retained-plan-reconciliation` using tools already on tip.

## Item 1 — unfinished goals / open checkboxes mapped

`python3 tools/check_completion.py` exit 0 on this branch proves retained open occurrences in `tasks/completion-historical.json` remain mapped. Plans under `docs/plans/2026-10-27-*.md` are intentionally **not** ledger inputs (`check_completion.py` scans `docs/superpowers/plans/*.md` and `docs/*plan*.md` non-recursively only).

## Item 2 — source modes + command environment

`tools/source_manifest.py` records mode + sha256 + allowlisted environment. Example manifests: `docs/verification/2026-12-10-identity-recovery-flake/manifest-before.json` (and after). Sibling layout for compare: `/abi` + `/wdbx` at CI pins.

## Item 3 — cohort binary build guard

`tools/tests/test_gate_scope.py` asserts each cohort's `cargo test` in `check.sh` is preceded by a matching `cargo build … --bins` with the same `-p` / `--features`.

## Item 4 — bound pins

Existing bound tests remain the authority (fixed-snapshot title search, cross-run cursor refusal, serialized ceilings, stream tap 4 MiB / 65_536 events / 16 KiB preview). No new unbound surface found that lacked a test during this Class A pass; v4 conversation search still delegates to list filtering via query fields covered by prior regression (`cd109d6` era). Durable admin search gaps belong to authority PR2, not this requirement.

## Ledger

`tasks/completion.json` → `retained-plan-reconciliation` status `complete` with `source`/`automated` passed pointing here.
