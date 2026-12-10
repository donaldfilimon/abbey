# Completion re-baseline (2026-12-10)

Freeze of `tasks/completion.json` against `main` tip `a0faacc8fd7a29d66ab7b051a7c4117bba406e40` before Class A lane work.

## Counts

- Requirements: 45
- Not `implemented`: **32** (matches the 2026-10-27 index expectation)
- `implemented`: 13
- In progress among the 32: `windows-foundation`, `runtime-contracts`, `model-request-validation`, `linux-service-foundation`, `dependency-security-remediation`

Dump: [`requirements.json`](2026-12-10-completion-rebaseline/requirements.json). Head: [`head.txt`](2026-12-10-completion-rebaseline/head.txt).

## Checker exits

| Command | Exit |
|---|---|
| `python3 tools/check_completion.py` | 0 |
| `python3 tools/check_claims_sync.py` | 0 (after pinned siblings present at `/abi`=`63d2bc0…`, `/wdbx`=`612d357…`) |

## Claims summary (`docs/claims.md`)

Schema: `3` · Digest: `a6d67502041f935110b83997d9a8c4e34deba1e4ca6c9319bc302a0cb34fbd28` · 42 Current · 5 Partial · 7 Proposed · 1 Blocked · 5 Out of scope.

## Already landed on this tip (ledger/plan checkboxes lag)

Recorded so Class A work does not re-implement:

- Authority Tasks 1–2: dead `v4_types` removed; migration 12 / schema 12 (see `2026-10-27-abbey-authority-tools-plan-task2.md`)
- Correctness Tasks 1–2: `tools/source_manifest.py`, `tools/flake_repeat.py`
- Desktop Task 1 (+ partial 2/10/12): component tests; Training/Cluster unavailable honesty; performance sample evaluator; Accessibility drivers behind opt-in vars
- Models Task 14 / 17: three-VM harness; Program 3 live capture contract draft
- Platforms Task 1 / 13: windows-foundation review; closure readiness inventory
- Main-sync Task 6: `2026-10-27-integration-gate.md` (`check.sh: OK` on `5472d40…`)
- Tip `a0faacc`: configurable prediction `RerankBounds`

## Not claimed here

No requirement was marked `complete`. No claim was promoted. Sibling and owner-block receipts are separate files from this freeze.
