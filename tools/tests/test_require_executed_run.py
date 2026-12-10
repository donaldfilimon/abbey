from __future__ import annotations

import importlib.util
from pathlib import Path
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "ci" / "require_executed_run.py"
SPEC = importlib.util.spec_from_file_location("require_executed_run", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)


class RunEvidence(unittest.TestCase):
    expected_sha = "a" * 40

    def evidence(
        self,
        run: dict,
        jobs: list[dict],
        *,
        require_platforms: tuple[str, ...] = (),
    ) -> tuple[bool, str]:
        complete_run = {
            "path": module.RUST_WORKFLOW_PATH,
            "head_sha": self.expected_sha,
            **run,
        }
        return module.run_is_real_evidence(
            complete_run,
            jobs,
            self.expected_sha,
            require_platforms=require_platforms,
        )

    def primary_job(self, *, conclusion: str = "success") -> dict:
        return {
            "name": module.PRIMARY_JOB,
            "conclusion": conclusion,
            "steps": [
                {"name": name, "conclusion": "success"}
                for name in sorted(module.REQUIRED_PRIMARY_STEPS)
            ],
        }

    def macos_job(self, *, conclusion: str = "success") -> dict:
        job = self.primary_job(conclusion=conclusion)
        job["name"] = module.MACOS_JOB
        return job

    def windows_job(self, *, conclusion: str = "success") -> dict:
        return {
            "name": module.WINDOWS_JOB,
            "conclusion": conclusion,
            "steps": [
                {"name": name, "conclusion": "success"}
                for name in sorted(module.REQUIRED_WINDOWS_STEPS)
            ],
        }

    def test_zero_job_startup_failure_is_not_evidence(self) -> None:
        # The exact shape this repository produced repeatedly on 2026-08-08.
        run = {"conclusion": "startup_failure", "status": "completed"}
        ok, reason = self.evidence(run, [])
        self.assertFalse(ok)
        self.assertIn("zero jobs", reason)

    def test_success_with_no_jobs_is_still_not_evidence(self) -> None:
        # Defensive: a green-looking conclusion with nothing executed must not
        # be able to close the phase.
        ok, reason = self.evidence(
            {"status": "completed", "conclusion": "success"}, []
        )
        self.assertFalse(ok)
        self.assertIn("zero jobs", reason)

    def test_failed_steps_are_execution_evidence_but_not_a_pass(self) -> None:
        run = {"status": "completed", "conclusion": "failure"}
        jobs = [{"name": module.PRIMARY_JOB, "conclusion": "failure", "steps": [
            {"name": "Gate both Abbey feature sets", "conclusion": "failure"}
        ]}]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertIn("executed", reason)

    def test_executed_and_successful_run_is_evidence(self) -> None:
        run = {"status": "completed", "conclusion": "success"}
        jobs = [self.primary_job()]
        ok, reason = self.evidence(run, jobs)
        self.assertTrue(ok, reason)
        self.assertIn("1 job", reason)

    def test_successful_macos_gate_is_narrow_execution_evidence(self) -> None:
        """macOS adjunct success is soft/narrow evidence only.

        It exercises the shared checkout, pinned siblings, check.sh gate,
        install smoke, etc. on one platform, but does not satisfy the
        ci-self-hosted-linux-proof requirement (Linux ARM64 primary + Windows).
        """
        run = {"status": "completed", "conclusion": "success"}
        job = self.primary_job()
        job["name"] = "gate (macOS ARM64 adjunct)"
        ok, reason = self.evidence(run, [job])
        self.assertTrue(ok, reason)
        self.assertIn("macOS ARM64", reason)

    def test_successful_hosted_fork_gate_is_narrow_execution_evidence(self) -> None:
        run = {"status": "completed", "conclusion": "success"}
        job = {
            "name": "gate (GitHub-hosted fork)",
            "conclusion": "success",
            "steps": [
                {"name": name, "conclusion": "success"}
                for name in (
                    "Check out Abbey",
                    "Check out the verified ABI dependency",
                    "Check out the public WDBX substrate",
                    "Install pinned ABI toolchain",
                    "Install pinned Abbey toolchain",
                    "Build the real ABI binary",
                    "Gate all portable Abbey modes",
                )
            ],
        }
        ok, reason = self.evidence(run, [job])
        self.assertTrue(ok, reason)
        self.assertIn("GitHub-hosted fork", reason)

    def test_skipped_jobs_do_not_count_as_execution(self) -> None:
        # A runner-availability guard that skips every job looks like a green
        # run but proves nothing about the gate.
        run = {"status": "completed", "conclusion": "success"}
        jobs = [{"name": "gate (macOS ARM64 adjunct)", "conclusion": "skipped", "steps": []}]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertIn("skipped", reason)

    def test_in_progress_sibling_with_succeeded_job_is_not_evidence(self) -> None:
        # Critical fix: a run with one succeeded job and one still-running job
        # is not evidence. This is the shape of polling a two-job matrix mid-flight.
        run = {"conclusion": None, "status": "in_progress"}
        jobs = [
            {"name": "gate (Linux ARM64)", "conclusion": "success"},
            {"name": "gate (macOS ARM64)", "conclusion": None}
        ]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertIn("in progress", reason)

    def test_single_in_progress_job_is_not_evidence(self) -> None:
        # Important fix: reason must not mislabel conclusion=None as "skipped".
        # conclusion=None means "hasn't finished", not "skipped by workflow logic".
        run = {"conclusion": None}
        jobs = [{"name": "gate (Linux ARM64)", "conclusion": None}]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertNotIn("skipped", reason)
        self.assertIn("in progress", reason)

    def test_run_status_in_progress_with_all_jobs_succeeded_is_not_evidence(self) -> None:
        # A run with status="in_progress" is not evidence even if all jobs
        # report success (they may not be the final state).
        run = {"conclusion": None, "status": "in_progress"}
        jobs = [
            {"name": "gate (Linux ARM64)", "conclusion": "success"},
            {"name": "gate (macOS ARM64)", "conclusion": "success"}
        ]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertIn("in_progress", reason)

    def test_missing_run_status_fails_closed(self) -> None:
        run = {"conclusion": "success"}
        jobs = [{"name": "gate", "conclusion": "success", "steps": []}]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertIn("status", reason)

    def test_failed_or_cancelled_run_cannot_pass_with_successful_jobs(self) -> None:
        jobs = [self.primary_job()]
        for conclusion in ("failure", "cancelled"):
            ok, reason = self.evidence(
                {"status": "completed", "conclusion": conclusion}, jobs
            )
            self.assertFalse(ok)
            self.assertIn("did not succeed", reason)

    def test_successful_job_requires_successful_executed_steps(self) -> None:
        run = {"status": "completed", "conclusion": "success"}
        invalid_steps = (
            [],
            [{"name": "check", "conclusion": "skipped"}],
            [{"name": "check", "conclusion": "failure"}],
            [{"name": "check", "conclusion": "cancelled"}],
            [{"name": "check", "conclusion": None}],
        )
        for steps in invalid_steps:
            ok, _ = self.evidence(
                run, [{"name": module.PRIMARY_JOB, "conclusion": "success", "steps": steps}]
            )
            self.assertFalse(ok)

    def test_skipped_setup_plus_successful_step_is_evidence(self) -> None:
        run = {"status": "completed", "conclusion": "success"}
        job = self.primary_job()
        job["steps"].insert(0, {"name": "optional setup", "conclusion": "skipped"})
        ok, reason = self.evidence(run, [job])
        self.assertTrue(ok, reason)
        self.assertIn("successful step", reason)

    def test_unrelated_workflow_and_stale_revision_fail_closed(self) -> None:
        run = {
            "status": "completed",
            "conclusion": "success",
            "path": ".github/workflows/other.yml",
        }
        ok, reason = self.evidence(run, [self.primary_job()])
        self.assertFalse(ok)
        self.assertIn("workflow path", reason)

        run = {
            "status": "completed",
            "conclusion": "success",
            "head_sha": "b" * 40,
        }
        ok, reason = self.evidence(run, [self.primary_job()])
        self.assertFalse(ok)
        self.assertIn("head SHA", reason)

    def test_primary_gate_and_every_required_step_are_mandatory(self) -> None:
        run = {"status": "completed", "conclusion": "success"}
        unrelated = self.primary_job()
        unrelated["name"] = "unrelated-success"
        ok, reason = self.evidence(run, [unrelated])
        self.assertFalse(ok)
        self.assertIn("at least one", reason)

        incomplete = self.primary_job()
        incomplete["steps"].pop()
        ok, reason = self.evidence(run, [incomplete])
        self.assertFalse(ok)
        self.assertIn("missing successful required steps", reason)

    def test_require_executed_run_rejects_a_run_whose_qualifying_job_was_skipped(
        self,
    ) -> None:
        run = {"status": "completed", "conclusion": "success"}
        jobs = [
            self.macos_job(),
            self.primary_job(conclusion="skipped"),
            self.windows_job(conclusion="skipped"),
        ]
        ok, reason = self.evidence(
            run, jobs, require_platforms=("macos", "linux", "windows")
        )
        self.assertFalse(ok)
        self.assertIn("skipped", reason)

    def test_require_executed_run_rejects_a_stale_head(self) -> None:
        run = {
            "status": "completed",
            "conclusion": "success",
            "head_sha": "b" * 40,
        }
        ok, reason = self.evidence(run, [self.primary_job()])
        self.assertFalse(ok)
        self.assertIn("head SHA", reason)

    def test_require_executed_run_requires_all_three_platform_jobs_when_asked(
        self,
    ) -> None:
        run = {"status": "completed", "conclusion": "success"}
        incomplete = [self.macos_job(), self.primary_job()]
        ok, reason = self.evidence(
            run, incomplete, require_platforms=("macos", "linux", "windows")
        )
        self.assertFalse(ok)
        self.assertIn("was not scheduled", reason)

        complete = [self.macos_job(), self.primary_job(), self.windows_job()]
        ok, reason = self.evidence(
            run, complete, require_platforms=("macos", "linux", "windows")
        )
        self.assertTrue(ok, reason)
        self.assertIn("job(s) executed", reason)

    def test_cancelled_jobs_never_count_as_success(self) -> None:
        run = {"status": "completed", "conclusion": "cancelled"}
        jobs = [self.primary_job(), self.macos_job(conclusion="cancelled")]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertIn("cancelled", reason)

        # Even a green run conclusion cannot launder a cancelled sibling job.
        run = {"status": "completed", "conclusion": "success"}
        jobs = [self.primary_job(), {"name": "cleanup", "conclusion": "cancelled", "steps": []}]
        ok, reason = self.evidence(run, jobs)
        self.assertFalse(ok)
        self.assertIn("cancelled", reason)
