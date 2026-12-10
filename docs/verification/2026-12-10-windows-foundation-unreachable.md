# Windows-foundation commit `5be3d25` unreachable (2026-12-10)

Plan: `docs/plans/2026-10-27-abbey-platforms-security-closure-plan.md`, Task 2
Step 1–2 and the medium findings F-1 / F-4 from
`docs/verification/2026-10-27-windows-foundation-review.md`.

## Revisions

| Item | Value |
|---|---|
| Task branch | `cursor/abbey-class-a-pr4-platforms-b2e3` |
| Branch base | `origin/cursor/abbey-class-a-pr1-correctness-b2e3` @ `00b9940a412d4623f8b92ec32d26ce1678b5375f` |
| `origin/main` at fetch | `57394ad40fde63dec8f7e6f310ca8209fa6e6952` (not an ancestor of PR1; PR1 carries additional Class A correctness commits, so platforms branched from PR1) |
| Requested integrate commit | `5be3d252a5a790afc12710aef0211bbdf111e430` |
| Adjacent ABI | `63d2bc0a393c3c3837eadab0d18bc2fc1fff5c78` |
| Adjacent WDBX | `612d3570f9ab0d842519aa4dbc4cb977aa33c9e0` |

## Reachability probes (all negative)

```text
git cat-file -t 5be3d252a5a790afc12710aef0211bbdf111e430
→ fatal: git cat-file: could not get object info

git fetch origin abbey/windows-foundation
→ fatal: couldn't find remote ref abbey/windows-foundation

git fetch origin 5be3d252a5a790afc12710aef0211bbdf111e430
→ fatal: remote error: upload-pack: not our ref …

gh api repos/donaldfilimon/abbey/commits/5be3d252a5a790afc12710aef0211bbdf111e430
→ HTTP 422 No commit found for SHA

GitHub code search for CreateNamedPipeW in donaldfilimon/abbey
→ only the review document, no Windows pipe sources
```

The owned worktree `.work/windows-foundation/abbey` is absent in this
environment. The review record (`ac95dc6`) is present; the commit bytes are
not.

## Medium findings status

| Finding | Status |
|---|---|
| F-1 undocumented `unsafe` / missing `// SAFETY:` | **Blocked** — source files (`src/daemon/windows.rs`, `src/runtime/supervisor/windows.rs`) are not on any reachable ref |
| F-4 absolute vs idle pipe timeouts | **Blocked** — same; cannot re-qualify pipe deadline semantics without the commit |

Per the plan, fixes land on the integration branch **after** the writer
releases `5be3d25` (Donald step). This Class A platforms lane therefore
**stops before** Task 2 cherry-pick and before native Windows OB-9 (Task 3).

## What this receipt does not claim

- No Windows named-pipe, Job Object, or `install.ps1` foundation is merged.
- No claim promotion for `windows-foundation` or `edition-windows-install-naming`.
- No native Windows compile or CI evidence.
