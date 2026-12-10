# identity-recovery-flake measurement (2026-12-10)

**Branch N — not reproduced.** This measures recurrence of
`tests/conversation_identity_cutover.rs::real_cli_recovers_committed_conversation_mirrors_after_failpoint`,
not cause. Original 2026-08-09 occurrence remains unattributed.

## Setup

| Item | Value |
|---|---|
| Abbey HEAD at start | `c566bc6` (PR1 branch tip before probe commit) |
| ABI | `63d2bc0a393c3c3837eadab0d18bc2fc1fff5c78` |
| WDBX | `612d3570f9ab0d842519aa4dbc4cb977aa33c9e0` |
| Filter | `real_cli_recovers_committed_conversation_mirrors_after_failpoint` |
| Runs per mode | 50 |
| Load burners | 4 (`nproc`) |
| Host | Linux cloud agent VM |
| Cohorts | Default workspace integration test only. `wdbx` / `personal-edition` cargo-arg pass-through is not in `tools/flake_repeat.py` yet; this integration binary is not feature-gated. |

## Results

| Mode | Runs | Failures | Max seconds |
|---|---|---|---|
| serial | 50 | 0 | 0.568 |
| parallel | 50 | 0 | 0.601 |
| load | 50 | 0 | 0.969 |

`parallel` here means `flake_repeat` omitted `--test-threads=1` while still filtering to a single test, so it is not concurrent multi-fixture journal-ownership evidence. Serial and load retain the Branch N measurement; a multi-test concurrent suite remains residual.

Controls still present in-tree: `shared_state_control_reproduces_the_missing_pending_marker_symptom`, `the_pending_marker_observer_uses_the_recovery_paths_rule`.

## Manifests

`manifest-before.json` captured before the harness. `manifest-after.json` is written after this receipt; any `--compare` against the before file will differ by this evidence directory itself. That does not invalidate the zero-failure measurement of the named test.

## Sentence

This measures recurrence, not cause.
