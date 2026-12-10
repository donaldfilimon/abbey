#!/usr/bin/env python3
"""Validate or refresh Abbey's generated capability-ledger documentation."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import signal
import stat
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
GENERATED_LEDGER = ROOT / "docs/claims.md"
DESKTOP_SUMMARY = ROOT / "desktop/README.md"
DOCUMENT_MODES = {
    ROOT / "AGENTS.md": "summary",
    ROOT / "CLAUDE.md": "summary",
    ROOT / "README.md": "summary",
    ROOT / "tasks/goals.md": "summary",
    ROOT / "tasks/todo.md": "summary",
    ROOT / "tasks/lessons.md": "summary",
    ROOT / "docs/architecture.md": "summary",
    ROOT / "docs/identity.md": "table",
    ROOT / "docs/production.md": "summary",
}
LEGACY_PREFIX = "<!-- abbey-claims-sha256: "
BEGIN_PREFIX = "<!-- BEGIN abbey-generated:claims-"
END_PREFIX = "<!-- END abbey-generated:claims-"
DESKTOP_BEGIN = "<!-- BEGIN abbey-generated:desktop-capability-summary -->"
DESKTOP_END = "<!-- END abbey-generated:desktop-capability-summary -->"
GOAL_OPEN = "<!-- abbey-goal"
GOAL_CLOSE = "-->"
GOAL_KEYS = {
    "id",
    "status",
    "implementation-evidence",
    "automated-test-evidence",
    "live-external-evidence",
    "next-action",
    "blocker-owner",
}
GOAL_STATUSES = {"todo", "in_progress", "blocked", "proposed", "done"}
FORBIDDEN_DRIFT = {
    ROOT / "src/deferred.rs": (
        "LoRA runners OOS",
        "local weights OOS",
        "NPU/TPU runtime OOS",
        "MCP/ACP host OOS",
    ),
    ROOT / "src/learn.rs": (
        "LoRA / fine-tune is Out of scope",
        "LoRA is out of scope",
        "oos:    LoRA runners",
        "oos:   LoRA / fine-tune",
    ),
    ROOT / "src/platform.rs": (
        "are Out of scope (`abbey claims oos`)",
        "# OOS: Abbey accelerator runtime",
        "accelerator runtime (see claims oos)",
    ),
    ROOT / "src/slash.rs": (
        "local weights OOS",
        "runners OOS",
        "bundled OOS",
        "host OOS",
    ),
    ROOT / "src/doctor.rs": ("LoRA OOS",),
    ROOT / "src/surfaces.rs": (
        "local weights OOS",
        'Abbey tool runtime", "—", "Out of scope',
    ),
    ROOT / "docs/architecture.md": (
        "weights/engine/host stay OOS",
        "OOS honesty pack — `oos`/`lora`/`weights`/`accel`/`shell`/`host`",
    ),
    ROOT / "tasks/goals.md": ("accelerator runtimes stay OOS",),
    ROOT / "CLAUDE.md": (
        "weights/engine/host OOS",
        "OOS honesty pack — lora/weights/accel/shell/host",
    ),
}
# (relative source dir, file extension, name-declaration pattern) triples
# searched when resolving a claim's `automated_test_refs` entries.
TEST_SOURCE_DIRS = (
    ("src", ".rs", re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(")),
    ("tests", ".rs", re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(")),
    (
        "desktop/src-tauri/src",
        ".rs",
        re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\("),
    ),
    (
        "crates/abbey-learning/src",
        ".rs",
        re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\("),
    ),
    (
        "crates/abbey-learning/tests",
        ".rs",
        re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\("),
    ),
    ("tools/tests", ".py", re.compile(r"\bdef\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(")),
)


def collect_test_names(root: Path) -> set[str]:
    """Every `fn <name>`/`def <name>` declared under the allowed test dirs.

    A claim's `automated_test_refs` entry is resolved against this set, not
    against its own path segment: the registry's `path::mod::name` refs often
    nest through a `tests` module that is not part of the file's own path, so
    membership (not a path-plus-grep lookup) is what "resolves somewhere
    under src/, tests/, desktop/src-tauri/src/, crates/abbey-learning/{src,tests}/,
    or tools/tests/" means.
    """
    names: set[str] = set()
    for rel_dir, extension, pattern in TEST_SOURCE_DIRS:
        base = root / rel_dir
        if not base.is_dir():
            continue
        for file in base.rglob(f"*{extension}"):
            try:
                text = file.read_text(encoding="utf-8", errors="ignore")
            except OSError:
                continue
            names.update(pattern.findall(text))
    return names


def validate_test_references(
    claims: list[dict[str, Any]], root: Path = ROOT
) -> list[str]:
    """Check every claim's `automated_test_refs` entries actually exist.

    An entry is one of three shapes:
      - `path::...::name` — `path` must be a real file and `name` must be a
        declared test function/def somewhere under the allowed test dirs
        (see `collect_test_names`).
      - a bare file path with no whitespace (e.g. `./check.sh`, a whole
        script or file used as evidence) — the file must exist.
      - free-form prose that happens to mention a filename (e.g. "workflow
        job steps in .github/workflows/rust.yml") — identified by containing
        whitespace, since no real path or test ref does; left unresolved
        deliberately, this is narrative evidence, not a checkable reference.
    Returns one message per unresolved entry; it does not raise, so callers
    can report every stale reference in one pass.
    """
    names = collect_test_names(root)
    problems: list[str] = []
    for claim in claims:
        claim_id = str(claim["id"])
        for ref in claim["evidence"]["automated_test_refs"]:
            if any(ch.isspace() for ch in ref):
                continue
            parts = ref.split("::")
            path = root / parts[0]
            if not path.is_file():
                problems.append(
                    f"claim {claim_id} test reference names a missing file: {ref}"
                )
                continue
            if len(parts) == 1:
                continue
            name = parts[-1]
            if name not in names:
                problems.append(
                    f"claim {claim_id} test reference does not resolve to a "
                    f"declared test: {ref}"
                )
    return problems


def is_stable_kebab_id(value: object) -> bool:
    if not isinstance(value, str):
        return False
    parts = value.split("-")
    return bool(parts) and all(
        bool(part)
        and all(
            character.isascii() and (character.islower() or character.isdigit())
            for character in part
        )
        for part in parts
    )


def is_stable_snake_id(value: object) -> bool:
    if not isinstance(value, str):
        return False
    parts = value.split("_")
    return bool(parts) and all(
        bool(part)
        and all(
            character.isascii() and (character.islower() or character.isdigit())
            for character in part
        )
        for part in parts
    )


def _quoted_ids(source: str, declaration: str) -> tuple[str, ...]:
    match = re.search(
        rf"export\s+const\s+{re.escape(declaration)}\s*=\s*\[(.*?)\]\s*as\s+const"
        r"(?:\s+satisfies\s+[^;]+)?;",
        source,
        re.DOTALL,
    )
    if match is None:
        raise ValueError(f"desktop TypeScript lacks {declaration}")
    return tuple(re.findall(r'"([^"]+)"', match.group(1)))


def desktop_inventory(
    rust_main: str,
    typescript_client: str,
    typescript_surfaces: str,
    generated_samples: str,
    readme: str = "",
) -> dict[str, tuple[str, ...] | tuple[tuple[str, str], ...]]:
    """Derive the desktop capability summary from its enumerated source surfaces."""

    handler = re.search(r"generate_handler!\s*\[(.*?)\]", rust_main, re.DOTALL)
    if handler is None:
        raise ValueError("desktop Rust entrypoint lacks generate_handler!")
    rust_commands = tuple(
        re.findall(r"\bcommands::(app_[a-z0-9_]+)\b", handler.group(1))
    )
    typescript_commands = _quoted_ids(typescript_client, "COMMANDS")
    # Protocol-v1/v3 read capabilities plus separately negotiated v4 admin grants
    # (tasks/automations/actions) that surfaces.ts may require.
    capabilities = _quoted_ids(generated_samples, "DESKTOP_READ_CAPABILITIES") + _quoted_ids(
        typescript_surfaces, "V4_ADMIN_CAPABILITIES"
    )
    surfaces_block = re.search(
        r"export\s+const\s+SURFACES\s*:[^=]+?=\s*\[(.*?)\]\s*as\s+const\s*;",
        typescript_surfaces,
        re.DOTALL,
    )
    if surfaces_block is None:
        raise ValueError("desktop TypeScript lacks SURFACES")
    surface_matches = tuple(
        re.finditer(
            # The id is captured permissively on purpose: a non-snake-case id
            # must be *seen* so the validation below can reject it. A
            # snake-case-only pattern would drop the entry from the
            # inventory and the inventory would silently disagree with the
            # TypeScript it claims to describe.
            r'\{\s*id:\s*"([^"]*)".*?\brequires:\s*(null|"([^"]*)")',
            surfaces_block.group(1),
            re.DOTALL,
        )
    )
    surfaces = tuple(
        (match.group(1), match.group(3) or "") for match in surface_matches
    )

    if not rust_commands:
        raise ValueError("desktop Rust invoke registry is empty")
    if rust_commands != typescript_commands:
        raise ValueError(
            "desktop command inventory drift: Rust generate_handler! and "
            "TypeScript COMMANDS differ"
        )
    if not capabilities:
        raise ValueError("desktop read capability inventory is empty")
    if not surfaces:
        raise ValueError("desktop surface inventory is empty")

    id_groups = {
        "command": rust_commands,
        "capability": capabilities,
        "surface": tuple(surface_id for surface_id, _ in surfaces),
    }
    for kind, identifiers in id_groups.items():
        if len(set(identifiers)) != len(identifiers):
            raise ValueError(f"duplicate desktop {kind} id")
        for identifier in identifiers:
            if not is_stable_snake_id(identifier):
                raise ValueError(f"invalid desktop {kind} id: {identifier}")
    for command in rust_commands:
        if not command.startswith("app_"):
            raise ValueError(f"desktop command lacks app_ prefix: {command}")

    capability_set = set(capabilities)
    available = tuple((surface, required) for surface, required in surfaces if required)
    unavailable = tuple(surface for surface, required in surfaces if not required)
    for surface, required in available:
        if required not in capability_set:
            raise ValueError(
                f"desktop surface {surface} requires undeclared capability {required}"
            )
    if readme:
        _check_desktop_readme(readme, rust_commands)
    return {
        "commands": rust_commands,
        "capabilities": capabilities,
        "available": available,
        "unavailable": unavailable,
    }


def _check_desktop_readme(readme: str, commands: tuple[str, ...]) -> None:
    """Fail when the hand-written command surface drifts from the code.

    The generated capability summary is machine-written, but the prose around
    it — the enumerated-command count and the "complete Tauri command
    surface" table — is hand-written. Nothing compared them to the code, so
    they rotted silently: the count lagged the enumeration and the table
    lost rows, including rows that predate the current cohort. Both are the
    same defect, so both are checked here.
    """
    count = re.search(r"(\d+)\s+commands are enumerated in `generate_handler!`", readme)
    if count is None:
        raise ValueError("desktop README lacks the enumerated-command count prose")
    stated = int(count.group(1))
    if stated != len(commands):
        raise ValueError(
            "desktop command count drift: the README says "
            f"{stated} commands, generate_handler! enumerates {len(commands)}"
        )

    documented = set(
        re.findall(r"^\|\s*`(app_[a-z0-9_]+)(?:\(|`)", readme, re.MULTILINE)
    )
    missing = [command for command in commands if command not in documented]
    if missing:
        raise ValueError(
            "desktop command table drift: the README's command table has no "
            "row for " + ", ".join(missing)
        )


def canonical_desktop_inventory() -> dict[
    str, tuple[str, ...] | tuple[tuple[str, str], ...]
]:
    return desktop_inventory(
        (ROOT / "desktop/src-tauri/src/main.rs").read_text(encoding="utf-8"),
        (ROOT / "desktop/src/ipc/client.ts").read_text(encoding="utf-8"),
        (ROOT / "desktop/src/surfaces.ts").read_text(encoding="utf-8"),
        (ROOT / "desktop/src/ipc/generated.samples.ts").read_text(encoding="utf-8"),
        (ROOT / "desktop/README.md").read_text(encoding="utf-8"),
    )


def render_desktop_summary(
    inventory: dict[str, tuple[str, ...] | tuple[tuple[str, str], ...]],
) -> str:
    commands = inventory["commands"]
    capabilities = inventory["capabilities"]
    available = inventory["available"]
    unavailable = inventory["unavailable"]
    return "\n".join(
        [
            DESKTOP_BEGIN,
            "<!-- Generated by tools/check_claims_sync.py; do not edit. -->",
            (
                f"Desktop source inventory: **{len(commands)} enumerated commands · "
                f"{len(capabilities)} read capabilities · {len(available)} available views · "
                f"{len(unavailable)} unavailable views**."
            ),
            "",
            "- Invoke IDs: " + ", ".join(f"`{item}`" for item in commands),
            "- Read capability IDs: " + ", ".join(f"`{item}`" for item in capabilities),
            "- Available view IDs: "
            + ", ".join(f"`{view}` → `{required}`" for view, required in available),
            "- Unavailable view IDs: " + ", ".join(f"`{item}`" for item in unavailable),
            DESKTOP_END,
        ]
    )


def replace_desktop_summary(text: str, replacement: str) -> str:
    if text.count(DESKTOP_BEGIN) > 1 or text.count(DESKTOP_END) > 1:
        raise ValueError("duplicate generated desktop capability summary")
    if (DESKTOP_BEGIN in text) != (DESKTOP_END in text):
        raise ValueError("incomplete generated desktop capability summary")
    if DESKTOP_BEGIN in text:
        prefix, rest = text.split(DESKTOP_BEGIN, 1)
        _, suffix = rest.split(DESKTOP_END, 1)
        return prefix + replacement + suffix
    anchor = "\n## The complete Tauri command surface"
    if anchor not in text:
        raise ValueError("desktop README lacks command-surface insertion point")
    return text.replace(anchor, f"\n\n{replacement}\n{anchor}", 1)


def pinned_toolchain_channel() -> str:
    """The toolchain channel `rust-toolchain.toml` pins."""
    manifest = ROOT / "rust-toolchain.toml"
    try:
        text = manifest.read_text(encoding="utf-8")
    except OSError:
        return ""
    match = re.search(r'^channel\s*=\s*"([^"]+)"', text, re.MULTILINE)
    return match.group(1) if match else ""


def pinned_toolchain_cargo() -> str | None:
    """The cargo of the toolchain `rust-toolchain.toml` pins, when resolvable.

    `rustup which cargo` is resolved with the repository as the working
    directory, so the answer follows this repository's toolchain override
    rather than the caller's default toolchain.

    `RUSTUP_TOOLCHAIN` would override that directory override, so it is
    removed for this call: an environment-selected toolchain is not the
    pinned one, and the manifest has to be built by the pinned one.
    """
    from shutil import which

    rustup = which("rustup")
    if rustup is None:
        return None
    env = os.environ.copy()
    env.pop("RUSTUP_TOOLCHAIN", None)
    try:
        result = subprocess.run(
            [rustup, "which", "cargo"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=60,
            env=env,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if result.returncode != 0:
        return None
    path = result.stdout.strip()
    if path and Path(path).is_file():
        return path
    return None


def cargo_builds_the_pinned_toolchain(cargo_bin: str) -> bool:
    """Whether `cargo_bin` would build with the pinned compiler.

    A cargo that is not rustup-managed does not read `rust-toolchain.toml`,
    so it would use whatever `rustc` it finds. Asking that `rustc` for its
    release is the only way to know whether the manifest would come from
    the qualified toolchain.
    """
    channel = pinned_toolchain_channel()
    if not channel:
        return True
    rustc = str(Path(cargo_bin).parent / "rustc")
    if not Path(rustc).is_file():
        return False
    try:
        result = subprocess.run(
            [rustc, "-vV"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    return result.returncode == 0 and f"release: {channel}" in result.stdout


def find_cargo() -> str:
    """The cargo that builds the claims manifest.

    The repository pins its compiler in `rust-toolchain.toml`, and the gate
    runs with that toolchain on `PATH`. A standalone run of this tool can
    find a *different* cargo first -- a Homebrew install, say -- and a
    non-rustup cargo does not read `rust-toolchain.toml`, so the manifest
    would then be produced by an unqualified compiler. Prefer the toolchain
    this repository pins, then the caller's cargo, then the usual install
    locations so the tool still works in a constrained sandbox without rustup.

    A candidate is only accepted when the compiler it would use is the
    pinned one, so the manifest can never be produced by an unqualified
    toolchain. When no candidate qualifies, this fails closed rather than
    falling back to an arbitrary compiler.
    """
    candidates: list[str] = []
    pinned = pinned_toolchain_cargo()
    if pinned:
        candidates.append(pinned)
    from shutil import which

    found = which("cargo")
    if found:
        candidates.append(found)
    candidates.extend(
        str(candidate)
        for candidate in (
            Path.home() / ".cargo/bin/cargo",
            Path("/opt/homebrew/bin/cargo"),
            Path("/usr/local/bin/cargo"),
        )
    )

    for candidate in candidates:
        path = Path(candidate)
        if not path.is_file() or not os.access(path, os.X_OK):
            continue
        if cargo_builds_the_pinned_toolchain(candidate):
            return candidate
    raise SystemExit(
        "the claims manifest requires the pinned toolchain "
        f"({pinned_toolchain_channel() or 'unknown channel'}); no cargo on "
        "this machine builds with it"
    )


def assert_qualified_toolchain() -> None:
    """Fail closed when the compiler could be substituted.

    `tools/toolchain_policy.py` is the repository's own rule against a Cargo
    configuration or environment that points the build at another compiler.
    The claims manifest is the canonical evidence anchor, so it must be
    produced by the qualified toolchain and not by a substituted one.
    """
    policy = ROOT / "tools" / "toolchain_policy.py"
    if not policy.is_file():
        raise SystemExit(
            "the toolchain policy is missing; the claims manifest cannot be "
            "qualified without it"
        )
    try:
        result = subprocess.run(
            [sys.executable, str(policy)],
            cwd=ROOT,
            capture_output=True,
            text=True,
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"could not run the toolchain policy check: {error}")
    if result.returncode != 0:
        raise SystemExit(
            "claims manifest requires the qualified toolchain: "
            + (result.stderr or result.stdout or "").strip()
        )


# The manifest is produced by a real `cargo run`, so this budget has to cover
# a *build* of the crate, not just the manifest emission. `check.sh` builds
# several feature cohorts before the synchronizer runs, so the default-feature
# binary is usually stale by the time the manifest is requested, and the
# rebuild of a ~90k-line crate plus its link step regularly exceeds a
# two-minute budget. A budget that is too small turns a normal rebuild into a
# spurious gate failure, so the default is generous and overridable.
DEFAULT_MANIFEST_TIMEOUT_SECONDS = 900
TIMEOUT_ENV = "ABBEY_CLAIMS_SYNC_TIMEOUT"


def manifest_timeout_seconds() -> int:
    raw = os.environ.get(TIMEOUT_ENV, "").strip()
    if not raw:
        return DEFAULT_MANIFEST_TIMEOUT_SECONDS
    try:
        value = int(raw)
    except ValueError:
        raise SystemExit(f"{TIMEOUT_ENV} must be a positive integer number of seconds")
    if value <= 0:
        raise SystemExit(f"{TIMEOUT_ENV} must be a positive integer number of seconds")
    return value


def run_manifest_command(
    command: list[str], env: dict[str, str], timeout: int
) -> tuple[str, str, int]:
    """Run the manifest command and return its stdout, stderr, and status.

    `cargo` spawns rustc children. Killing only cargo on a timeout leaves
    those children running against the shared target directory, so the build
    runs in its own process group and the whole group is torn down.
    """
    isolated_group = os.name == "posix"
    try:
        process = subprocess.Popen(
            command,
            cwd=ROOT,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
            start_new_session=isolated_group,
        )
    except OSError as error:
        raise SystemExit(f"could not start the claims manifest build: {error}")
    try:
        stdout, stderr = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        if isolated_group:
            try:
                os.killpg(os.getpgid(process.pid), signal.SIGKILL)
            except (OSError, ProcessLookupError):
                process.kill()
        else:
            process.kill()
        process.wait()
        if isolated_group:
            # POSIX communicate has no pipe-reader threads. Close our readers
            # directly: draining to EOF could hang on an escaped descendant
            # that inherited a writer. Windows communicate uses reader threads;
            # closing their buffered streams can block, so this cleanup is
            # deliberately POSIX-only until Windows process-tree teardown exists.
            process.stdout.close()
            process.stderr.close()
        # A bare traceback here hides the fact that the tool was still
        # compiling; say what happened and how to widen the budget.
        raise SystemExit(
            "claims manifest timed out while building `abbey`; rerun with a "
            f"larger budget, e.g. {TIMEOUT_ENV}=1800"
        )
    return stdout, stderr, process.returncode


def canonical_manifest() -> tuple[dict[str, Any], str]:
    assert_qualified_toolchain()
    cargo_bin = find_cargo()
    env = os.environ.copy()
    # Prepend unconditionally: the cargo that is about to run has to find the
    # matching rustc and rustdoc beside it, and a cargo directory that is on
    # PATH but not first would be shadowed by an earlier one.
    env["PATH"] = f"{Path(cargo_bin).parent}{os.pathsep}{env.get('PATH', '')}"
    # `--locked` keeps the tracked lockfile from being rewritten by a
    # resolved-graph difference: this step must not change the repository.
    command = [
        cargo_bin,
        "run",
        "--quiet",
        "--locked",
        "--bin",
        "abbey",
        "--",
        "claims",
        "manifest",
    ]
    stdout, stderr, status = run_manifest_command(
        command, env, manifest_timeout_seconds()
    )
    if status != 0:
        # cargo's real diagnosis is on stderr. Reporting only the exit status
        # would hide a compile error behind "returned non-zero exit status" —
        # surface it instead.
        detail = (stderr or stdout or "").strip()
        raise SystemExit(
            "claims manifest build failed:\n"
            + (detail or f"`cargo run` exited {status}")
        )
    try:
        raw = json.loads(stdout)
    except json.JSONDecodeError as error:
        raise SystemExit(
            "claims manifest is not valid JSON; the binary printed something "
            f"other than the manifest: {error}"
        )
    manifest = normalize_manifest(raw)
    canonical = json.dumps(manifest, ensure_ascii=False, separators=(",", ":"))
    return manifest, hashlib.sha256(canonical.encode()).hexdigest()


def normalize_manifest(raw: object) -> dict[str, Any]:
    if not isinstance(raw, dict):
        raise ValueError("claims manifest must be a JSON object")
    # Schema 3 adds failed/expired evidence channels while preserving independent
    # verified channels. Older readers cannot interpret those states safely.
    if raw.get("schema_version") != 3:
        raise ValueError("claims manifest schema_version must be 3")
    claims = raw.get("claims")
    if not isinstance(claims, list) or not claims:
        raise ValueError("claims manifest must contain a non-empty claims array")

    required = {
        "id",
        "name",
        "status",
        "note",
        "instead",
        "evidence",
        "next_action",
        "blocker_owner",
    }
    ids: set[str] = set()
    names: set[str] = set()
    statuses = {
        "current",
        "partial",
        "proposed",
        "blocked",
        "out_of_scope",
        # Terminal lifecycle states (constitution decision 68). Empty in a
        # healthy registry, but the allowlist must admit them BEFORE a claim
        # needs one -- otherwise the first real failure breaks the sync tool.
        "failed",
        "revoked",
        "superseded",
        "expired",
    }
    for index, claim in enumerate(claims):
        if not isinstance(claim, dict):
            raise ValueError(f"claim {index} must be an object")
        missing = required - claim.keys()
        if missing:
            raise ValueError(f"claim {index} missing fields: {sorted(missing)}")
        extra = claim.keys() - required
        if extra:
            raise ValueError(f"claim {index} has unknown fields: {sorted(extra)}")
        claim_id = claim["id"]
        name = claim["name"]
        if not is_stable_kebab_id(claim_id):
            raise ValueError(f"claim {index} has an invalid id")
        if claim_id in ids:
            raise ValueError(f"duplicate claim id: {claim_id}")
        for field in ("name", "note", "next_action"):
            value = claim[field]
            if not isinstance(value, str) or not value.strip():
                raise ValueError(f"claim {claim_id} has an invalid {field}")
        for field in ("instead", "blocker_owner"):
            value = claim[field]
            if value is not None and (not isinstance(value, str) or not value.strip()):
                raise ValueError(f"claim {claim_id} has an invalid {field}")
        if name in names:
            raise ValueError(f"duplicate claim name: {name}")
        if claim["status"] not in statuses:
            raise ValueError(f"claim {claim_id} has an unknown status")
        evidence = claim["evidence"]
        if not isinstance(evidence, dict):
            raise ValueError(f"claim {claim_id} evidence must be an object")
        evidence_keys = {
            "implementation_refs",
            "automated_test_refs",
            "local_live",
            "external_required",
        }
        if evidence.keys() != evidence_keys:
            raise ValueError(f"claim {claim_id} has invalid evidence fields")
        for refs_key in ("implementation_refs", "automated_test_refs"):
            refs = evidence[refs_key]
            if not isinstance(refs, list) or any(
                not isinstance(item, str) or not item.strip() for item in refs
            ):
                raise ValueError(f"claim {claim_id} has invalid {refs_key}")
            if len(refs) != len(set(refs)):
                raise ValueError(f"claim {claim_id} has duplicate {refs_key}")
        for state_key in ("local_live", "external_required"):
            validate_evidence_state(claim_id, state_key, evidence[state_key])
        ids.add(claim_id)
        names.add(name)
    validate_claim_semantics(claims, ids)
    return raw


def validate_evidence_state(claim_id: str, field: str, value: object) -> str:
    if not isinstance(value, dict) or value.get("state") not in {
        "verified",
        "required",
        "failed",
        "expired",
        "not_required",
    }:
        raise ValueError(f"claim {claim_id} has invalid {field} state")
    state = str(value["state"])
    expected = {"state", "reason"} if state == "not_required" else {"state", "refs"}
    if value.keys() != expected:
        raise ValueError(f"claim {claim_id} has invalid {field} fields")
    if state == "not_required":
        reason = value["reason"]
        if not isinstance(reason, str) or not reason.strip():
            raise ValueError(f"claim {claim_id} lacks {field} rationale")
        return state
    refs = value["refs"]
    if (
        not isinstance(refs, list)
        or not refs
        or any(not isinstance(item, str) or not item.strip() for item in refs)
    ):
        raise ValueError(f"claim {claim_id} has empty {field} refs")
    if len(refs) != len(set(refs)):
        raise ValueError(f"claim {claim_id} has duplicate {field} refs")
    return state


def validate_claim_semantics(claims: list[dict[str, Any]], claim_ids: set[str]) -> None:
    """Independently enforce the Rust registry's evidence/status contract."""
    for claim in claims:
        claim_id = str(claim["id"])
        status = str(claim["status"])
        evidence = claim["evidence"]
        assert isinstance(evidence, dict)
        implementation = evidence["implementation_refs"]
        tests = evidence["automated_test_refs"]
        local_state = str(evidence["local_live"]["state"])
        external_state = str(evidence["external_required"]["state"])
        built = bool(implementation) and bool(tests)
        blocker = claim["blocker_owner"]

        if (
            status
            in {"current", "partial", "blocked", "failed", "expired", "out_of_scope"}
            and not built
        ):
            raise ValueError(
                f"{status} claim {claim_id} requires implementation and test evidence"
            )
        unsatisfied = {"required", "failed", "expired"}
        if status == "current" and unsatisfied.intersection({local_state, external_state}):
            raise ValueError(f"Current claim {claim_id} cannot carry required evidence")
        if status == "partial" and not unsatisfied.intersection({local_state, external_state}):
            raise ValueError(f"Partial claim {claim_id} must identify missing proof")
        if status == "proposed":
            if implementation or tests:
                raise ValueError(
                    f"Proposed claim {claim_id} cannot carry shipped evidence"
                )
            if local_state != "required":
                raise ValueError(f"Proposed claim {claim_id} must require local proof")
        if status == "blocked":
            if external_state not in unsatisfied:
                raise ValueError(
                    f"Blocked claim {claim_id} must require external evidence"
                )
            if blocker is None:
                raise ValueError(
                    f"Blocked claim {claim_id} must identify a blocker owner"
                )
        elif blocker is not None:
            raise ValueError(f"{status} claim {claim_id} cannot carry a blocker owner")
        if status == "failed" and local_state == "verified" and external_state != "failed":
            raise ValueError(
                f"Failed claim {claim_id} cannot retain verified local evidence"
            )
        if status == "revoked" and "required" in {local_state, external_state}:
            raise ValueError(
                f"Revoked claim {claim_id} cannot leave evidence outstanding"
            )
        if status == "superseded":
            replacement = claim["instead"]
            if replacement not in claim_ids or replacement == claim_id:
                raise ValueError(
                    f"Superseded claim {claim_id} must name an existing replacement"
                )
        if status == "expired" and local_state not in {"required", "expired"} and external_state != "expired":
            raise ValueError(f"Expired claim {claim_id} must require fresh local proof")
        if status == "out_of_scope" and {
            local_state,
            external_state,
        } != {"not_required"}:
            raise ValueError(
                f"Out-of-scope claim {claim_id} cannot carry evidence state"
            )


def markdown_cell(value: object) -> str:
    if value is None:
        return "—"
    if isinstance(value, dict):
        state = str(value.get("state", "unknown"))
        detail = value.get("refs", value.get("reason", ""))
        if isinstance(detail, list):
            detail_text = "; ".join(str(item) for item in detail)
        else:
            detail_text = str(detail)
        text = f"{state}: {detail_text}".rstrip(": ")
    elif isinstance(value, list):
        text = "; ".join(str(item) for item in value) or "—"
    else:
        text = str(value) or "—"
    return text.replace("|", "\\|").replace("\n", " ")


def claim_rows(manifest: dict[str, Any]) -> list[dict[str, Any]]:
    claims = manifest["claims"]
    assert isinstance(claims, list)
    return claims


def status_counts(manifest: dict[str, Any]) -> str:
    positional = ("current", "partial", "proposed", "blocked", "out_of_scope")
    lifecycle = ("failed", "revoked", "superseded", "expired")
    order = positional + lifecycle
    labels = {
        "current": "Current",
        "partial": "Partial",
        "proposed": "Proposed",
        "blocked": "Blocked",
        "out_of_scope": "Out of scope",
        "failed": "Failed",
        "revoked": "Revoked",
        "superseded": "Superseded",
        "expired": "Expired",
    }
    counts = {status: 0 for status in order}
    for claim in claim_rows(manifest):
        status = str(claim["status"])
        counts[status] = counts.get(status, 0) + 1
    # Positional states always report, including a zero, because a zero there
    # is itself a finding. Lifecycle states report only when occupied, so a
    # healthy ledger header does not carry four permanent zeroes.
    shown = [s for s in positional] + [s for s in lifecycle if counts[s]]
    return " · ".join(f"{counts[status]} {labels[status]}" for status in shown)


def status_label(status: object) -> str:
    return {
        "current": "Current",
        "partial": "Partial",
        "proposed": "Proposed",
        "blocked": "Blocked",
        "out_of_scope": "Out of scope",
        "failed": "Failed",
        "revoked": "Revoked",
        "superseded": "Superseded",
        "expired": "Expired",
    }.get(str(status), str(status))


def parse_goal_metadata(text: str) -> list[dict[str, str]]:
    lines = text.splitlines()
    goals: list[dict[str, str]] = []
    ids: set[str] = set()
    index = 0
    while index < len(lines):
        if not lines[index].startswith("## "):
            index += 1
            continue
        title = lines[index][3:].strip()
        heading_line = index + 1
        if not title:
            raise ValueError(f"goals.md:{heading_line}: empty goal heading")
        index += 1
        if index >= len(lines) or lines[index].strip() != GOAL_OPEN:
            raise ValueError(
                f"goals.md:{heading_line}: `{title}` lacks adjacent goal metadata"
            )
        index += 1
        metadata: dict[str, str] = {"title": title}
        while index < len(lines) and lines[index].strip() != GOAL_CLOSE:
            line_number = index + 1
            line = lines[index].strip()
            if not line or ":" not in line:
                raise ValueError(
                    f"goals.md:{line_number}: malformed metadata for `{title}`"
                )
            key, value = (part.strip() for part in line.split(":", 1))
            if key not in GOAL_KEYS:
                raise ValueError(
                    f"goals.md:{line_number}: unknown goal metadata key `{key}`"
                )
            if key in metadata:
                raise ValueError(
                    f"goals.md:{line_number}: duplicate goal metadata key `{key}`"
                )
            if not value:
                raise ValueError(
                    f"goals.md:{line_number}: empty goal metadata value `{key}`"
                )
            metadata[key] = value
            index += 1
        if index >= len(lines):
            raise ValueError(
                f"goals.md:{heading_line}: unclosed metadata for `{title}`"
            )
        index += 1
        required = GOAL_KEYS - {"blocker-owner"}
        missing = required - metadata.keys()
        if missing:
            raise ValueError(f"goal `{title}` missing metadata: {sorted(missing)}")
        goal_id = metadata["id"]
        if not is_stable_kebab_id(goal_id):
            raise ValueError(f"goal `{title}` has invalid stable id `{goal_id}`")
        if goal_id in ids:
            raise ValueError(f"duplicate goal id: {goal_id}")
        ids.add(goal_id)
        status = metadata["status"]
        if status not in GOAL_STATUSES:
            raise ValueError(f"goal `{title}` has unknown status `{status}`")
        if status == "blocked" and not metadata.get("blocker-owner"):
            raise ValueError(f"blocked goal `{title}` lacks blocker-owner")
        if status != "blocked" and metadata.get("blocker-owner"):
            raise ValueError(f"nonblocked goal `{title}` cannot carry blocker-owner")
        goals.append(metadata)
    if not goals:
        raise ValueError("goals.md contains no structured goals")
    return goals


def workflow_summary(goals_text: str, todo_text: str) -> str:
    goals = parse_goal_metadata(goals_text)
    status_order = ("done", "in_progress", "todo", "proposed", "blocked")
    statuses = {status: 0 for status in status_order}
    for goal in goals:
        statuses[goal["status"]] += 1
    checked = sum(
        1 for line in todo_text.splitlines() if line.lstrip().startswith("- [x]")
    )
    open_items = sum(
        1 for line in todo_text.splitlines() if line.lstrip().startswith("- [ ]")
    )
    status_text = ", ".join(
        f"{statuses[status]} {status}" for status in status_order if statuses[status]
    )
    goal_noun = "goal" if len(goals) == 1 else "goals"
    todo_noun = "todo" if open_items == 1 else "todos"
    return (
        f"{len(goals)} {goal_noun} ({status_text}) · "
        f"{checked} checked / {open_items} open {todo_noun}"
    )


def relative_ledger_link(path: Path) -> str:
    if path.parent == ROOT:
        return "docs/claims.md"
    if path.parent == ROOT / "docs":
        return "claims.md"
    return "../docs/claims.md"


def render_region(
    mode: str,
    manifest: dict[str, Any],
    digest: str,
    document: Path,
    workflow: str,
) -> str:
    begin = f"<!-- BEGIN abbey-generated:claims-{mode} -->"
    end = f"<!-- END abbey-generated:claims-{mode} -->"
    source = "`src/claims.rs`"
    link = relative_ledger_link(document)
    lines = [begin, "<!-- Generated by tools/check_claims_sync.py; do not edit. -->"]
    lines.append(
        f"Canonical capability ledger: **{status_counts(manifest)}** "
        f"([full evidence]({link})). Source: {source}; "
        f"schema {manifest['schema_version']}; digest `{digest}`."
    )
    lines.append(
        f"Executable workflow ledger: **{workflow}** "
        "(stable goal metadata in `tasks/goals.md`)."
    )
    if mode == "table":
        lines.extend(
            [
                "",
                "| Stable ID | Status | Capability | Evidence boundary |",
                "| --- | --- | --- | --- |",
            ]
        )
        for claim in claim_rows(manifest):
            lines.append(
                "| `{}` | {} | {} | {} |".format(
                    markdown_cell(claim["id"]),
                    markdown_cell(status_label(claim["status"])),
                    markdown_cell(claim["name"]),
                    markdown_cell(claim["note"]),
                )
            )
    lines.append(end)
    return "\n".join(lines)


def render_evidence_document(
    manifest: dict[str, Any], digest: str, workflow: str
) -> str:
    lines = [
        "# Abbey capability evidence",
        "",
        "This file is generated from `src/claims.rs` by "
        "`tools/check_claims_sync.py --write`. Do not edit it by hand.",
        "",
        f"Schema: `{manifest['schema_version']}` · Digest: `{digest}` · "
        f"{status_counts(manifest)}.",
        "",
        f"Workflow ledger: {workflow}. Goal evidence remains canonical in "
        "[`tasks/goals.md`](../tasks/goals.md).",
        "",
        "| Stable ID | Status | Capability | Implementation evidence | Automated tests | Local/live evidence | External evidence required | Next action | Blocker owner |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for claim in claim_rows(manifest):
        evidence = claim["evidence"]
        if not isinstance(evidence, dict):
            raise ValueError(f"claim {claim['id']} evidence must be an object")
        lines.append(
            "| `{}` | {} | {} | {} | {} | {} | {} | {} | {} |".format(
                markdown_cell(claim["id"]),
                markdown_cell(status_label(claim["status"])),
                markdown_cell(claim["name"]),
                markdown_cell(evidence.get("implementation_refs")),
                markdown_cell(evidence.get("automated_test_refs")),
                markdown_cell(evidence.get("local_live")),
                markdown_cell(evidence.get("external_required")),
                markdown_cell(claim["next_action"]),
                markdown_cell(claim["blocker_owner"]),
            )
        )
    return "\n".join(lines) + "\n"


def replace_generated_region(text: str, mode: str, replacement: str) -> str:
    begin = f"<!-- BEGIN abbey-generated:claims-{mode} -->"
    end = f"<!-- END abbey-generated:claims-{mode} -->"
    generated_begins = [
        line.strip()
        for line in text.splitlines()
        if line.strip().startswith(BEGIN_PREFIX)
    ]
    generated_ends = [
        line.strip()
        for line in text.splitlines()
        if line.strip().startswith(END_PREFIX)
    ]
    unknown = [marker for marker in generated_begins if marker != begin]
    unknown.extend(marker for marker in generated_ends if marker != end)
    if unknown:
        raise ValueError(f"unknown generated claims region: {unknown[0]}")
    if text.count(begin) > 1 or text.count(end) > 1:
        raise ValueError(f"duplicate generated claims-{mode} region")
    if (begin in text) != (end in text):
        raise ValueError(f"incomplete generated claims-{mode} region")
    if begin in text:
        prefix, rest = text.split(begin, 1)
        _, suffix = rest.split(end, 1)
        return prefix + replacement + suffix

    lines = text.splitlines()
    legacy = [
        index for index, line in enumerate(lines) if line.startswith(LEGACY_PREFIX)
    ]
    if len(legacy) > 1:
        raise ValueError("multiple legacy claims digest markers")
    if legacy:
        insertion = legacy[0]
        lines.pop(insertion)
    else:
        insertion = 1 if lines and lines[0].startswith("#") else 0
    lines[insertion:insertion] = ["", replacement, ""]
    result = "\n".join(lines)
    return result + ("\n" if text.endswith("\n") and not result.endswith("\n") else "")


def atomic_write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    mode = stat.S_IMODE(path.stat().st_mode) if path.exists() else 0o644
    descriptor, temporary = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        os.fchmod(descriptor, mode)
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            handle.write(text)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def synchronized_documents(manifest: dict[str, Any], digest: str) -> dict[Path, str]:
    goals_text = (ROOT / "tasks/goals.md").read_text(encoding="utf-8")
    todo_text = (ROOT / "tasks/todo.md").read_text(encoding="utf-8")
    workflow = workflow_summary(goals_text, todo_text)
    rendered: dict[Path, str] = {}
    for path, mode in DOCUMENT_MODES.items():
        text = path.read_text(encoding="utf-8")
        if (
            path == ROOT / "AGENTS.md"
            and "\n| Claim | Status | Evidence boundary |" in text
        ):
            prefix, legacy = text.split("\n(source: `src/claims.rs`", 1)
            _, suffix = legacy.split("\n## Gotchas", 1)
            text = (
                prefix.rstrip()
                + "\n\nThe generated canonical table above is authoritative; "
                "`abbey claims manifest` exposes the same typed registry.\n\n## Gotchas"
                + suffix
            )
        begin = f"<!-- BEGIN abbey-generated:claims-{mode} -->"
        if begin not in text:
            raise ValueError(
                f"{path.relative_to(ROOT)} lacks its generated claims region"
            )
        region = render_region(mode, manifest, digest, path, workflow)
        rendered[path] = replace_generated_region(text, mode, region)
    rendered[GENERATED_LEDGER] = render_evidence_document(manifest, digest, workflow)
    desktop_text = DESKTOP_SUMMARY.read_text(encoding="utf-8")
    try:
        inventory = canonical_desktop_inventory()
    except ValueError as error:
        raise SystemExit(f"desktop source inventory is inconsistent: {error}")
    rendered[DESKTOP_SUMMARY] = replace_desktop_summary(
        desktop_text, render_desktop_summary(inventory)
    )
    return rendered


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--write",
        action="store_true",
        help="atomically refresh generated claim regions and the evidence ledger",
    )
    args = parser.parse_args()

    manifest, digest = canonical_manifest()
    failures: list[str] = []
    for path, expected in synchronized_documents(manifest, digest).items():
        actual = path.read_text(encoding="utf-8") if path.exists() else ""
        if args.write:
            if actual != expected:
                atomic_write(path, expected)
                print(f"updated {path.relative_to(ROOT)}")
        elif actual != expected:
            failures.append(str(path.relative_to(ROOT)))

    for path, forbidden_phrases in FORBIDDEN_DRIFT.items():
        text = path.read_text(encoding="utf-8")
        for phrase in forbidden_phrases:
            if phrase in text:
                failures.append(f"{path.relative_to(ROOT)} contains stale `{phrase}`")

    failures.extend(validate_test_references(manifest["claims"]))

    if failures:
        joined = ", ".join(failures)
        raise SystemExit(
            f"claims/docs synchronization is stale: {joined}; "
            "run python3 tools/check_claims_sync.py --write"
        )
    print(
        f"claims/docs: OK ({len(claim_rows(manifest))} claims, "
        f"schema {manifest['schema_version']}, sha256 {digest})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
