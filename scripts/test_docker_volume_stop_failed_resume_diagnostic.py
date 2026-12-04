from __future__ import annotations

import copy
import hashlib
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from docker_build_control import BuildControlError, canonical
from docker_volume_failed_diagnostic_quarantine import RESUME_DIAGNOSTIC_ERROR_PREFIX
from docker_volume_stop_failed_resume_diagnostic import (
    _validate_post_stop_process_tree,
    _verify_stopped_container,
    validate_failed_resume_diagnostic,
)


def _sha(value: object) -> str:
    return hashlib.sha256(canonical(value)).hexdigest()


class StopFailedResumeDiagnosticTests(unittest.TestCase):
    def setUp(self) -> None:
        self.attempt = "d" * 32
        self.resume_attempt = "4" * 32
        self.backend = "a" * 64
        self.frontend = "b" * 64
        self.image = "sha256:" + "e" * 64
        self.compose = {
            "name": "proj",
            "services": {
                "backend": {"image": self.image},
                "frontend": {"image": self.image},
            },
        }
        self.config_sha = _sha(self.compose)
        self.dev_terminal = {
            "schema": "fullmag.docker-build-operation.v1",
            "phase": "development",
            "state": "failed-confirmed",
            "attempt": self.attempt,
            "compose_project": "proj",
            "control_volume": "vol",
            "state_root": "/state/root",
            "backend_container": self.backend,
            "frontend_container": self.frontend,
            "inputs": {"source_root": "/src"},
        }
        self.resume_terminal = {
            "schema": "fullmag.docker-build-operation.v1",
            "phase": "resume",
            "state": "failed-confirmed",
            "attempt": self.resume_attempt,
            "compose_project": "proj",
            "control_volume": "vol",
            "config_sha256": self.config_sha,
            "state_root": "/state/root",
            "backend_container": self.backend,
            "frontend_container": self.frontend,
            "backend_started_at": "2026-12-02T14:39:58.264513029Z",
            "frontend_started_at": "2026-12-02T12:27:11.597635607Z",
            "error": RESUME_DIAGNOSTIC_ERROR_PREFIX + " timeout",
            "inputs": {
                "attempt": self.attempt,
                "config_sha256": self.config_sha,
                "image_id": self.image,
                "source_root": "/src",
            },
        }
        self.process = {
            "schema": "fullmag.docker-process-tree.v1",
            "state": "failed_outcome_retained",
            "api_diagnostic_only": True,
            "api_pid": 25341,
            "api_failure_fence": "/opt/fullmag/runtime-control/runtime-service/api-failure-" + "1" * 32 + ".json",
        }

    def test_accepts_valid_diagnostic_failed_resume_and_rejects_mutations(self) -> None:
        pins = validate_failed_resume_diagnostic(
            self.dev_terminal,
            self.resume_terminal,
            self.compose,
            self.process,
            copy.deepcopy(self.process),
            attempt=self.attempt,
            resume_attempt=self.resume_attempt,
            config_sha256=self.config_sha,
            project="proj",
            volume="vol",
            source="/src",
        )
        self.assertEqual(pins["backend_id"], self.backend)
        self.assertEqual(pins["frontend_id"], self.frontend)

        bad_proc = {**self.process, "api_diagnostic_only": False}
        with self.assertRaises(BuildControlError):
            validate_failed_resume_diagnostic(
                self.dev_terminal,
                self.resume_terminal,
                self.compose,
                bad_proc,
                bad_proc,
                attempt=self.attempt,
                resume_attempt=self.resume_attempt,
                config_sha256=self.config_sha,
                project="proj",
                volume="vol",
                source="/src",
            )

        with self.assertRaises(BuildControlError):
            validate_failed_resume_diagnostic(
                self.dev_terminal,
                self.resume_terminal,
                self.compose,
                self.process,
                {**self.process, "api_pid": 99},
                attempt=self.attempt,
                resume_attempt=self.resume_attempt,
                config_sha256=self.config_sha,
                project="proj",
                volume="vol",
                source="/src",
            )

        bad_resume = copy.deepcopy(self.resume_terminal)
        bad_resume["error"] = "unrelated failure"
        with self.assertRaises(BuildControlError):
            validate_failed_resume_diagnostic(
                self.dev_terminal,
                bad_resume,
                self.compose,
                self.process,
                self.process,
                attempt=self.attempt,
                resume_attempt=self.resume_attempt,
                config_sha256=self.config_sha,
                project="proj",
                volume="vol",
                source="/src",
            )

        bad_dev = {**self.dev_terminal, "backend_container": self.frontend}
        with self.assertRaises(BuildControlError):
            validate_failed_resume_diagnostic(
                bad_dev,
                self.resume_terminal,
                self.compose,
                self.process,
                self.process,
                attempt=self.attempt,
                resume_attempt=self.resume_attempt,
                config_sha256=self.config_sha,
                project="proj",
                volume="vol",
                source="/src",
            )

    def test_verify_stopped_container_accepts_backend_exit_one_only(self) -> None:
        pin = {"id": self.backend, "image_id": self.image, "started_at": "2026-12-02T14:39:58Z"}
        row = {
            "Id": self.backend,
            "Image": self.image,
            "Config": {},
            "HostConfig": {},
            "Mounts": [],
            "State": {
                "Running": False,
                "Pid": 0,
                "OOMKilled": False,
                "ExitCode": 1,
                "StartedAt": "2026-12-02T14:39:58Z",
                "FinishedAt": "2026-12-03T14:55:40Z",
            },
        }
        verified = _verify_stopped_container(row, pin, "backend")
        self.assertEqual(verified["exit_code"], 1)
        with self.assertRaises(BuildControlError):
            _verify_stopped_container(row, pin, "frontend")
        row_sigkill = copy.deepcopy(row)
        row_sigkill["State"]["ExitCode"] = 137
        with self.assertRaises(BuildControlError):
            _verify_stopped_container(row_sigkill, pin, "backend")

    def test_validate_post_stop_process_tree_accepts_shutdown_unknown_only(self) -> None:
        before = {
            **self.process,
            "accepted_store": "/state/runs/docker-all/session-store",
            "bootstrap": {"schema": "fullmag.docker-accepted-store-bootstrap.v1"},
            "error": "runtime service ownership was not confirmed",
            "qualification": "NOT VERIFIED",
        }
        after = {
            **before,
            "state": "shutdown_unknown",
            "api_exit_code": -15,
            "shutdown_error": "no pinned runtime service owner was available for authenticated drain",
        }
        _validate_post_stop_process_tree(before, copy.deepcopy(before))
        _validate_post_stop_process_tree(before, after)

        with self.assertRaises(BuildControlError):
            _validate_post_stop_process_tree(before, {**after, "error": "tampered"})
        with self.assertRaises(BuildControlError):
            _validate_post_stop_process_tree(before, {**after, "api_pid": 999})
        with self.assertRaises(BuildControlError):
            _validate_post_stop_process_tree(before, {**after, "extra": 1})


if __name__ == "__main__":
    unittest.main()
