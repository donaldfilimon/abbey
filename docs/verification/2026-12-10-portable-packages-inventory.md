# Portable package services inventory (Task 14 Step 1 only)

**Date:** 2026-12-10 (America/New_York)
**Scope:** repo inventory only. **STOP** before OB-8 / OB-9 / OB-10 package
journeys and before notarization OB-1…4. Do not promote
`desktop-tauri-react` or `portable-package-services` to Current.

## Current packaging targets

| Edition | Config | Identifier | Bundle targets today |
|---|---|---|---|
| Safe | `desktop/src-tauri/tauri.conf.json` | `com.donaldfilimon.abbey` | `app`, `dmg` (macOS) |
| Personal | `desktop/src-tauri/tauri.personal.conf.json` (overlay) | `com.donaldfilimon.abbey-personal` | inherits safe targets; updater endpoint `latest-personal.json` |

## Installers / services

| Path | Role | Gap |
|---|---|---|
| `install.sh` | Unix CLI + `abbeyd` + completions | Not a desktop GUI installer |
| `install.ps1` | Windows CLI + PowerShell completions (no daemon) | Desktop MSI/NSIS not declared; OB-9 journey pending |
| `tools/linux_user_service.py` | Linux user-service helper for daemon | No deb/AppImage desktop bundle ids yet; OB-8 pending |

## Acceptance gaps (inventory only)

- Windows MSI/NSIS identifiers per edition: **missing** (Task 14 Step 2 not in this PR).
- Linux deb/AppImage identifiers per edition: **missing** (Task 14 Step 2 not in this PR).
- Linux X11/Wayland/portal capture detection tests: **missing** (Task 14 Step 3; runtime proof is OB-8).
- Authenticode / Linux package signing keys: **owner OB-10**.
- Executed Windows 11 ARM and Ubuntu ARM64 package journeys: **owner OB-9 / OB-8**.

## Explicit stop

This receipt records inventory only. No claim promotion. Notarization
OB-1…4 and package journeys OB-8/9/10 remain Donald/owner steps.
