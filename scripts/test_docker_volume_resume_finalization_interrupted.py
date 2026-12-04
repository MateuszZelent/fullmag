from __future__ import annotations

import copy
import hashlib
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from docker_build_control import BuildControlError, canonical
from docker_volume_reconcile import commit_script
from docker_volume_resume_finalization_interrupted import (
    SCHEMA,
    validate_failed_resume,
)


def _sha(value: object) -> str:
    return hashlib.sha256(canonical(value)).hexdigest()


class InterruptedResumeFinalizationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.token = "4" * 32
        self.parent_attempt = "d" * 32
        self.backend = "a" * 64
        self.frontend = "b" * 64
        self.compose = {
            "name": "project",
            "services": {
                "backend": {"image": "sha256:" + "1" * 64},
                "frontend": {"image": "sha256:" + "1" * 64},
            },
        }
        self.config_sha = _sha(self.compose)
        self.scope = dict(token=self.token, project="project", volume="control", source="/source")
        self.parent_terminal = {
            "schema": "fullmag.docker-build-operation.v1",
            "phase": "development",
            "state": "failed-confirmed",
            "attempt": self.parent_attempt,
            "compose_project": "project",
            "control_volume": "control",
            "inputs": {"source_root": "/source"},
        }
        self.error = "Runtime admission failed; services retained: runtime service ownership was not confirmed"
        self.receipt = {
            "schema": "fullmag.docker-build-operation.v1",
            "phase": "resume",
            "state": "failed-confirmed",
            "attempt": self.token,
            "compose_project": "project",
            "control_volume": "control",
            "helper_container": "fullmag-control-" + self.token,
            "backend_container": self.backend,
            "frontend_container": self.frontend,
            "backend_started_at": "2026-12-02T14:39:58.264513029Z",
            "frontend_started_at": "2026-12-02T12:27:11.597635607Z",
            "finished_at": 1796228252.48,
            "filesystem_after": {"available_bytes": 1024},
            "error": self.error,
            "inputs": {
                "attempt": self.parent_attempt,
                "config_sha256": self.config_sha,
                "source_root": "/source",
            },
        }
        self.process_failure = {
            "schema": "fullmag.docker-process-tree.v1",
            "state": "failed_outcome_retained",
            "api_diagnostic_only": True,
            "api_pid": 25341,
        }
        self.readiness_failure = {
            "backend_container_id": self.backend,
            "backend_started_at": self.receipt["backend_started_at"],
            "error": self.error,
        }

    def test_accepts_complete_failed_confirmed_resume_and_rejects_drift(self) -> None:
        validate_failed_resume(
            self.receipt,
            self.parent_terminal,
            self.compose,
            self.process_failure,
            self.readiness_failure,
            **self.scope,
        )

        for key, bad in (
            ("state", "outcome-unknown-resources-retained"),
            ("phase", "iteration"),
            ("finished_at", True),
            ("error", "   "),
            ("helper_container", "fullmag-control-" + "9" * 32),
            ("backend_container", self.frontend),
        ):
            mutated = copy.deepcopy(self.receipt)
            mutated[key] = bad
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                validate_failed_resume(
                    mutated,
                    self.parent_terminal,
                    self.compose,
                    self.process_failure,
                    self.readiness_failure,
                    **self.scope,
                )

        bad_readiness = {**self.readiness_failure, "error": "different error"}
        with self.assertRaises(BuildControlError):
            validate_failed_resume(
                self.receipt,
                self.parent_terminal,
                self.compose,
                self.process_failure,
                bad_readiness,
                **self.scope,
            )

        bad_compose = copy.deepcopy(self.compose)
        bad_compose["name"] = "other"
        with self.assertRaises(BuildControlError):
            validate_failed_resume(
                self.receipt,
                self.parent_terminal,
                bad_compose,
                self.process_failure,
                self.readiness_failure,
                **self.scope,
            )

    def test_commit_script_allows_failure_terminal_only_without_verified_pointer(self) -> None:
        class Control:
            def path(self, name: str) -> str:
                return "/control/" + name

        request = {
            "schema": SCHEMA,
            "attempt": self.token,
            "unknown_receipt_sha256": "e" * 64,
        }
        root = "resume/attempts/" + self.token
        script = commit_script(
            Control(),
            root,
            request,
            root + "/reconciliation/" + "f" * 64,
            "f" * 64,
            "e" * 64,
            phase="resume",
            publish_verified=False,
        )
        self.assertIn(f"/control/{root}/terminal.json", script)
        self.assertIn("/control/resume/current.json", script)
        self.assertNotIn("/verified.json", script)

        with self.assertRaises(BuildControlError):
            commit_script(
                Control(),
                root,
                request,
                root + "/reconciliation/" + "f" * 64,
                "f" * 64,
                "e" * 64,
                phase="resume",
                publish_verified=True,
            )


if __name__ == "__main__":
    unittest.main()
