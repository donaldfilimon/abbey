# Linux service foundation — repo-side gap map (2026-12-10)

Plan: `docs/plans/2026-10-27-abbey-platforms-security-closure-plan.md`, Task 7
Step 1. Native Ubuntu ARM64 (Step 3 / OB-8) is **out of scope** for this
Class A lane.

## Acceptance clause → existing coverage

| Acceptance clause | Existing automated coverage | Gap |
|---|---|---|
| Edition-isolated service (distinct unit name, config dir, state dir, bearer, socket) | `test_personal_ready_and_isolated`; `test_eager_identity_isolated_for_both_editions`; Rust `fixed_paths_bind_edition_and_ignore_environment_overrides` | Explicit unit/state-name disjointness assertion named in the plan |
| Desktop discovery/startup integration (edition-matched paths, no XDG redirect) | `src/daemon/installed_service/tests.rs` (`fixed_paths_*`, credential authenticate, production disabled off-Linux) | Named plan test `desktop_discovers_the_edition_matched_user_service` alias |
| Owner-only credentials | `test_unknown_unit_and_insecure_token`; `test_install_retains_secret_and_uninstall_state`; `inspect` mode/owner checks | None for fixture layer |
| Exact Unix framing/correlation/cancellation parity | Rust daemon suites (`tests/daemon_*.rs`); controller only probes authenticated `daemon status --json` with protocol/schema pairs `(1,2)`/`(2,3)` | Controller does not speak wire framing; intentional. No gap for Task 7 fixtures |
| install/start/status/stop/restart/uninstall API | `Controller` methods + tests covering install/start/status/uninstall; restart via `test`-adjacent start/stop | Explicit `test_uninstall_retains_user_state` name (behavior already in `test_install_retains_secret_and_uninstall_state`) |
| Native Ubuntu ARM64 install/start/status/cancel/restart/uninstall | none | **OB-8 / Donald** — `ubuntu_arm64` + `native_ci` stay blocked |

## Step 2 closures (this lane)

- Add `test_personal_and_safe_units_never_share_a_name_or_state_dir`
- Add `test_uninstall_retains_user_state` (retention of bearer + runtime state)
- Add `desktop_discovers_the_edition_matched_user_service` in
  `src/daemon/installed_service/tests.rs` (edition path binding)

## Not claimed

- No native systemd execution on Ubuntu ARM64
- No `linux-service-foundation` status → `complete`
- No claim promotion
