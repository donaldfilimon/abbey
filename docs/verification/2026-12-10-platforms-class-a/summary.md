# Class A platforms lane summary (2026-12-10)

Branch: `cursor/abbey-class-a-pr4-platforms-b2e3`  
Base: `origin/cursor/abbey-class-a-pr1-correctness-b2e3`  
Siblings: ABI `63d2bc0`, WDBX `612d357`

## Landed

| Item | Result |
|---|---|
| Windows `5be3d25` integrate + F-1/F-4 | **Stopped** — commit unreachable (`windows-foundation-unreachable.md`) |
| linux-service-foundation repo-side | Gap map + named unit/state/uninstall/desktop discovery tests |
| model-store-isolation | Branch A; edition-scoped `MODELS_DIR`; ledger `complete` |
| Security pins / dep-security local half | Reconciliation + strict-audit decision receipts; dep-scan log |
| three-platform-artifact-ci guards | `--require-platforms`, cancelled/skipped rejection, release attestations |

## Focused verification

- `edition` lib tests, `model_inventory` lib tests, `edition_isolation` (default + personal-edition)
- `python3 -m unittest tools.tests.test_require_executed_run tools.tests.test_workflow_guards tools.tests.test_linux_user_service`

## Stop gates (Donald / OB)

- OB-9 + `5be3d25` writer release / F-1+F-4 fixes / native Windows CI
- OB-6 macOS runner; OB-8 Linux runner + native linux-service
- OB-10 signing keys; three-platform artifact run (Task 12)
- Donald approve ticking compatible-security-pins boxes; strict-audit option choice
- OB-19 independent final review / final-closure
