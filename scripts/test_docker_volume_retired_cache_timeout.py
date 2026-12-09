"""Publish a failure-only terminal for a cache write after a proven retirement."""
import copy
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from contextlib import ExitStack, redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from docker_build_control import BuildControlError, canonical
import docker_dev
import docker_volume_stop_diagnostic as diagnostic
import docker_volume_retired_cache_timeout as subject


def raw(value):
    return canonical(value) + b"\n"


def sha(content):
    return hashlib.sha256(content).hexdigest()


class HelperObservation(unittest.TestCase):
    busy = "Retired cache timeout: an active exec remains on the original helper"
    inputs = ("control", "source", "attempt", "helper", "receipt", "archive")

    def test_discards_a_busy_observation_and_requires_a_complete_quiescent_one(self):
        plan = {"complete": True}
        with patch("docker_volume_retired_cache_timeout_probe.observe",
                   side_effect=[BuildControlError(self.busy), plan]) as observe, patch("time.sleep"):
            self.assertEqual(subject._observe_attempt(*self.inputs), plan)
        self.assertEqual([call.args for call in observe.call_args_list], [self.inputs, self.inputs])

    def test_persistent_exec_and_other_refusals_do_not_produce_evidence(self):
        for message, count in ((self.busy, 5), ("retired container ID is present", 1)):
            with self.subTest(message=message), patch("docker_volume_retired_cache_timeout_probe.observe",
                    side_effect=BuildControlError(message)) as observe, patch("time.sleep"):
                with self.assertRaisesRegex(BuildControlError, message):
                    subject._observe_attempt(*self.inputs)
                self.assertEqual(observe.call_count, count)


class Reconcile(unittest.TestCase):
    def setUp(self):
        self.attempt, self.helper = "a" * 32, "b" * 64
        self.root = "development/attempts/" + self.attempt
        self.selected = Path("/source")
        self.control = Mock(project="group", volume="control", namespace="")
        self.control._inspect_operation_helper.return_value = self.helper
        self.args = SimpleNamespace(source_root=self.selected, attempt=self.attempt,
            receipt_sha256="", archive_sha256="7" * 64, preview=True, apply=False, expected_plan_sha256=None)
        original = {"schema": "fullmag.docker-build-operation.v1", "phase": "development",
                    "state": "outcome-unknown-resources-retained", "attempt": self.attempt,
                    "compose_project": "group", "control_volume": "control",
                    "helper_container": "fullmag-control-" + self.attempt,
                    "inputs": {"source_root": "/source"}, "error": subject.WRITE_TIMEOUT, "finished_at": 123.5}
        self.unknown = raw(original)
        self.args.receipt_sha256 = sha(self.unknown)
        self.files = {"active": (self.attempt + "\n").encode(),
                      self.root + "/receipt.json": self.unknown,
                      "development/current.json": b"old current\n", "backend/group-storage.json": b"old registry\n",
                      self.root + "/backend-cache.json": b"confirmed cache\n"}
        self.dev_image = "sha256:" + "5" * 64
        self.files["image-dev/verified.json"] = raw({"schema": "fullmag.docker-build-operation.v1",
            "phase": "image-dev", "state": "succeeded", "compose_project": "group",
            "control_volume": "control", "image_id": self.dev_image, "attempt": "5" * 32})
        self.observation = {"schema": "fullmag.retired-cache-timeout-observation.v1", "attempt": self.attempt,
            "compose_project": "group", "control_volume": "control", "source_root": "/source", "source_commit": "1" * 40,
            "helper_container_id": self.helper, "receipt_sha256": self.args.receipt_sha256,
            "archive_sha256": self.args.archive_sha256,
            "files_sha256": {p: sha(v) for p, v in self.files.items() if p != "active"},
            "absent_paths": [self.root + "/compose.json", self.root + "/group-ledger.json", "activation/active"],
            "network": {"id": "8" * 64}, "directory_entries": {}, "directory_inodes": {}}
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        def intercept(name, action):
            return self.stack.enter_context(patch.object(subject, name, side_effect=action))
        intercept("_identity_and_control", lambda source: (self.selected, {}, self.control))
        intercept("_control_raw", lambda control, path, **kwargs: self.read(path, **kwargs))
        intercept("_read_from_original_helper", lambda control, helper, path, **kwargs: self.read(path, **kwargs))
        self.logged = intercept("_validate_helper_logged", lambda helper: "READY\nLOGGED\n")
        self.observe = intercept("_observe_attempt", lambda *args: self.plan())
        self.precheck = intercept("_verify_publication", lambda *args: None)
        self.publish = intercept("_publish_helper_reconciliation", self.write)
        self.wait = intercept("_wait_for_helper_exit", self.release)

    def read(self, path, *, optional=False, maximum=None):
        if optional:
            return self.files.get(path)
        return self.files[path]

    def plan(self):
        doc = copy.deepcopy(self.observation)
        doc["plan_sha256"] = sha(canonical(doc))
        return doc

    def write(self, control, helper, *, root, active_sha256, receipt_sha256, proof_raw, terminal_raw,
              proof_name, retired_cache_plan):
        self.assertEqual((helper, root, active_sha256, receipt_sha256), (
            self.helper, self.root, sha(self.files["active"]), sha(self.unknown)))
        self.assertEqual(retired_cache_plan, self.plan())
        self.assertEqual(self.files.setdefault(root + "/" + proof_name, proof_raw), proof_raw)
        self.assertEqual(self.files.setdefault(root + "/terminal.json", terminal_raw), terminal_raw)

    def release(self, helper):
        self.assertEqual(helper, self.helper)
        self.files.pop("active")
        return 0

    def apply(self):
        self.args.preview, self.args.apply = False, True
        self.args.expected_plan_sha256 = self.plan()["plan_sha256"]
        return subject.reconcile(self.args)

    def test_preview_reads_only_and_requires_the_original_logged_lease(self):
        before = copy.deepcopy(self.files)
        self.assertEqual(subject.reconcile(self.args)["plan_sha256"], self.plan()["plan_sha256"])
        self.assertEqual(self.files, before)
        self.logged.assert_called()
        self.publish.assert_not_called()
        self.wait.assert_not_called()
        self.assertEqual(self.control.image, self.dev_image)
        self.precheck.assert_called_once()

    def test_preview_refuses_when_the_original_helper_cannot_verify_the_publication_boundary(self):
        self.precheck.side_effect = BuildControlError("late cache writer")
        with self.assertRaises(BuildControlError):
            subject.reconcile(self.args)
        self.publish.assert_not_called()

    def test_refuses_a_helper_image_verified_for_a_different_group(self):
        image = json.loads(self.files["image-dev/verified.json"])
        self.files["image-dev/verified.json"] = raw(dict(image, compose_project="another-group"))
        with self.assertRaises(BuildControlError):
            subject.reconcile(self.args)
        self.observe.assert_not_called()

    def test_apply_only_records_the_failure_and_leaves_prior_runtime_and_cache_intact(self):
        before = copy.deepcopy(self.files)
        result = self.apply()
        self.assertGreaterEqual(self.observe.call_count, 2)
        self.publish.assert_called_once()
        self.wait.assert_called_once()
        terminal = json.loads(self.files[self.root + "/terminal.json"])
        self.assertEqual(terminal["state"], "failed-confirmed")
        self.assertEqual(terminal["original_receipt_sha256"], sha(self.unknown))
        self.assertEqual(result["terminal_sha256"], sha(self.files[self.root + "/terminal.json"]))
        for path, data in before.items():
            if path != "active":
                self.assertEqual(self.files[path], data)
        self.assertFalse(result["replacement_started"])

    def test_after_lost_acknowledgement_same_receipt_can_be_read_without_a_second_publication(self):
        self.wait.side_effect = BuildControlError("client acknowledgement lost")
        try:
            self.apply()
        except BuildControlError:
            pass
        self.files.pop("active", None)
        self.wait.reset_mock()
        self.assertEqual(self.apply()["terminal_sha256"], sha(self.files[self.root + "/terminal.json"]))
        self.publish.assert_called_once()
        self.wait.assert_not_called()

    def test_changed_observation_or_mismatched_pin_refuses_publication(self):
        first = self.plan()
        self.observation["network"]["id"] = "9" * 64
        second = self.plan()
        self.observation["network"]["id"] = "8" * 64
        self.observe.side_effect = [first, second]
        with self.assertRaises(BuildControlError):
            self.apply()
        self.publish.assert_not_called()
        self.observe.side_effect = lambda *a: first
        self.args.expected_plan_sha256 = "f" * 64
        with self.assertRaises(BuildControlError):
            subject.reconcile(self.args)
        self.publish.assert_not_called()

    def test_conflicting_partial_proof_and_other_active_lease_are_preserved(self):
        path = self.root + "/" + subject.PROOF_NAME
        self.files[path] = b"other proof"
        with self.assertRaises(BuildControlError):
            self.apply()
        self.assertEqual(self.files[path], b"other proof")
        self.files["active"] = b"other lease\n"
        with self.assertRaises(BuildControlError):
            self.apply()
        self.publish.assert_not_called()

    def test_tampered_published_terminal_fails_readback(self):
        self.apply()
        path = self.root + "/terminal.json"
        self.files[path] = raw(dict(json.loads(self.files[path]), state="succeeded"))
        with self.assertRaises(BuildControlError):
            self.apply()
        self.publish.assert_called_once()

    @unittest.skipUnless(sys.platform.startswith("linux"), "exercises Linux control-volume file semantics")
    def test_guards_check_the_actual_cache_file_and_forbid_new_compose(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            for path, data in self.files.items():
                target = base / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            self.control.path.side_effect = lambda p: str(base / p)
            guard = subject.publication_guard(self.control, self.root, self.plan())
            def execute():
                return subprocess.run(["bash", "-euo", "pipefail", "-c",
                                       guard + "\nverify_retired_cache"], capture_output=True).returncode
            self.assertEqual(execute(), 0)
            registry = base / "backend/group-storage.json"
            registry.write_bytes(b"late publish")
            self.assertNotEqual(execute(), 0)
            registry.write_bytes(self.files["backend/group-storage.json"])
            (base / self.root / "compose.json").write_text("{}")
            self.assertNotEqual(execute(), 0)

    @unittest.skipUnless(sys.platform.startswith("linux"), "exercises inode identity and directory locks")
    def test_identical_replacement_directory_and_concurrent_writer_are_refused(self):
        import fcntl
        import os
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            for path, data in self.files.items():
                target = base / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            ledger = base / "private/ledger"
            ledger.mkdir(parents=True)
            stat = ledger.stat()
            self.observation.update(directory_entries={"private/ledger": []},
                                    directory_inodes={"private/ledger": f"{stat.st_dev}:{stat.st_ino}"})
            self.control.path.side_effect = lambda p: str(base / p)
            guard = subject.publication_guard(self.control, self.root, self.plan())
            def execute():
                return subprocess.run(["bash", "-euo", "pipefail", "-c",
                                       guard + "\nverify_retired_cache"], capture_output=True).returncode
            self.assertEqual(execute(), 0)
            fd = os.open(base / self.root, os.O_RDONLY)
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                self.assertNotEqual(execute(), 0)
            finally:
                os.close(fd)
            ledger.rename(ledger.with_name("old"))
            ledger.mkdir()
            self.assertNotEqual(execute(), 0)

    def test_operator_entry_requires_an_explicit_mode_and_routes_to_confirmation(self):
        argv = ["confirm-retired-cache-timeout", "--source-root", "/source", "--attempt", self.attempt,
                "--receipt-sha256", self.args.receipt_sha256, "--archive-sha256", self.args.archive_sha256]
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
            docker_dev._parser().parse_args(argv)
        with patch.object(subject, "reconcile", return_value={"state": "preview-passed"}) as run, redirect_stdout(StringIO()):
            self.assertEqual(docker_dev.main(argv + ["--preview"]), 0)
        self.assertTrue(run.call_args.args[0].preview)

    @unittest.skipUnless(sys.platform.startswith("linux"), "exercises the original Linux helper shell")
    def test_writer_refuses_a_late_cache_change_between_proof_and_terminal(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            for path, data in self.files.items():
                target = base / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            self.control.path.side_effect = lambda p: str(base / p)
            self.control._namespace_guard.side_effect = lambda script: script
            def execute(*argv, **kwargs):
                self.assertEqual(argv[:7], ("exec", "--user", "65532:65532", self.helper, "/bin/bash", "-euo", "pipefail"))
                script = argv[-1].replace("sync /control;", "sync " + temp + ";")
                boundary = "verify_retired_cache; "
                self.assertEqual(script.count(boundary), 2)
                before, after = script.rsplit(boundary, 1)
                script = before + "printf late > " + str(base / "backend/group-storage.json") + "; " + boundary + after
                return subprocess.run(["bash", "-euo", "pipefail", "-c", script], capture_output=True)
            with patch.object(diagnostic, "docker_capture", side_effect=execute), self.assertRaises(BuildControlError):
                diagnostic._publish_helper_reconciliation(self.control, self.helper, root=self.root,
                    active_sha256=sha(self.files["active"]), receipt_sha256=sha(self.unknown), proof_raw=b"test\n",
                    terminal_raw=b"failure\n", proof_name=subject.PROOF_NAME, retired_cache_plan=self.plan())
            self.assertTrue((base / self.root / subject.PROOF_NAME).is_file())
            self.assertFalse((base / self.root / "terminal.json").exists())


if __name__ == "__main__":
    unittest.main()
