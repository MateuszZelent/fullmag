"""An interrupted GUI launcher can only observe its exact pending start."""
import os
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch
from pathlib import Path
from types import SimpleNamespace

import docker_volume_reconcile as rec
from docker_build_control import BuildControl, BuildControlError, canonical
import docker_volume_development_observe as watch


class InterruptedStartTests(unittest.TestCase):
    def setUp(self):
        self.control = SimpleNamespace(project="proj", volume="vol", path=BuildControl.path)
        self.args = SimpleNamespace(attempt="a" * 32, port=3397, helper_container_id="e" * 64)
        self.receipt = dict(schema="fullmag.docker-build-operation.v1", phase="development",
                            attempt=self.args.attempt, state="starting-services", ui_mode="gui",
                            compose_preflight="PASS", compose_project="proj", control_volume="vol",
                            ledger_profile="group-ledger-v1", helper_container="fullmag-control-" + self.args.attempt,
                            inputs=dict(source_root="/src", image_id="sha256:" + "d" * 64),
                            backend_container="b" * 64, frontend_container="c" * 64,
                            backend_started_at="boot1", frontend_started_at="boot2")
        self.doc = {"name": "proj", "services": {
            "backend": {"image": "sha256:" + "d" * 64, "environment": {}},
            "frontend": {"ports": [{"host_ip": "127.0.0.1", "published": 3397}]}}}

    def check(self, log=b"READY\nLOGGED\n"):
        watch.check_pending(self.control, self.args, Path("/src"), self.receipt, self.doc, log)

    def test_exact_disconnected_observer(self):
        self.check()
        for log in (b"READY\n", b"", b"READY\nLOGGED\nLOGGED\n"):
            with self.assertRaises(BuildControlError):
                self.check(log)

    def test_observer_requires_the_original_podman_binding(self):
        from docker_engine_inventory import EngineBinding, engine_scope
        binding = EngineBinding(Path("/main"), "podman", "unix:///socket", ("docker",),
                                "a" * 64, "b" * 64, "1000", ("native-inspect",))
        with patch("docker_engine_inventory.resolve_engine", return_value=binding), engine_scope():
            with self.assertRaisesRegex(BuildControlError, "engine binding"):
                self.check()
            self.receipt["engine_binding"] = dict(binding.to_record(), session_sha256="c" * 64)
            with self.assertRaisesRegex(BuildControlError, "engine binding"):
                self.check()
            self.receipt["engine_binding"] = binding.to_record()
            self.check()

    def test_refuse_cross_group_and_finished_attempts(self):
        for key in ("attempt", "compose_project", "control_volume", "state", "ui_mode",
                    "backend_container", "frontend_container", "ledger_profile", "helper_container"):
            with self.subTest(key=key), patch.dict(self.receipt, {key: "x"}), self.assertRaises(BuildControlError):
                self.check()

    def test_reject_startup_solve_and_other_ports(self):
        self.args.port = 3398
        with self.assertRaises(BuildControlError):
            self.check()
        self.args.port = 3397
        self.doc["services"]["backend"]["environment"]["FULLMAG_STARTUP_ENABLED"] = "1"
        with self.assertRaises(BuildControlError):
            self.check()

    def test_owner_image_matches_launcher_and_observer_image_stays_separate(self):
        # A regular DEV launch pins the base image. A fresh ledger instead
        # requires the Python helper after the archive proof has been checked.
        base = "example.invalid/base@sha256:" + "7" * 64
        dev_image = "sha256:" + "8" * 64
        generation = {"generation": "f" * 32}
        for record, expected in ((None, base), (generation, dev_image)):
            with self.subTest(generation=record), patch(
                "docker_volume_fresh_runtime.pinned_group_archive"
            ) as validate:
                control = SimpleNamespace(image=base, read=Mock(return_value=record))
                owner = watch._owner_control(control, dev_image)
                control.image = dev_image
                self.assertEqual(owner.image, expected)
                self.assertEqual(control.image, dev_image)
                control.read.assert_called_once_with("group-ledger-generation.json", optional=True)
                if record is None:
                    validate.assert_not_called()
                else:
                    validate.assert_called_once_with(control, record)

    def test_observer_rejects_malformed_ledger_instead_of_guessing_an_image(self):
        control = SimpleNamespace(image="base", project="proj", read=Mock(return_value={}))
        with self.assertRaises(BuildControlError):
            watch._owner_control(control, "sha256:" + "8" * 64)

    def test_changed_lease_never_advances_to_service_observation(self):
        self.control._inspect_operation_helper = Mock(side_effect=BuildControlError("wrong image"))
        with patch.object(watch.dev, "docker_text") as read_service:
            with self.assertRaisesRegex(BuildControlError, "wrong image"):
                watch._services(self.control, self.args, self.receipt, self.doc, {})
            read_service.assert_not_called()
        self.control._inspect_operation_helper.assert_called_once_with(
            {"receipt": self.receipt}, expected_id=self.args.helper_container_id
        )

    def test_publication_requires_exact_schema_and_success(self):
        request = dict(attempt=self.args.attempt, unknown_receipt_sha256="b" * 64)
        root = "development/attempts/" + self.args.attempt
        def claim(verified=True):
            return rec.claim_script(self.control, root, request, "b" * 64, phase="development",
                                    publish_verified=verified)
        with self.assertRaises(BuildControlError):
            claim()
        request["schema"] = watch.SCHEMA
        with self.assertRaises(BuildControlError):
            claim(False)
        script = claim()
        self.assertIn("flock -n 9", script)
        self.assertLess(script.index("/development/verified.json"), script.rindex("/terminal.json"))
        self.assertNotIn("rm /control/active", script)

    @unittest.skipUnless(os.name == "posix" and shutil.which("flock"), "Linux lease protocol")
    def test_existing_owner_and_unchanged_input_required_for_terminal_last(self):
        token = self.args.attempt
        original = canonical(self.receipt) + b"\n"
        root = "development/attempts/" + token
        request = dict(schema=watch.SCHEMA, attempt=token, unknown_receipt_sha256=rec.digest(original))
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            attempt = base / root
            attempt.mkdir(parents=True)
            (base / "active").write_text(token + "\n")
            for name in ("receipt.json", "unknown-receipt.json"):
                (attempt / name).write_bytes(original)
            data = canonical({**self.receipt, "state": "succeeded"}) + b"\n"
            journal = attempt / "reconciliation" / rec.digest(data)
            journal.mkdir(parents=True)
            (journal / "result.json").write_bytes(data)
            script = rec.claim_script(self.control, root, request, rec.digest(original), phase="development")
            def publish():
                return subprocess.run(["bash", "-euo", "pipefail", "-c", script.replace("/control", directory)],
                                      input=b"BEGIN\nCOMMIT " + rec.digest(data).encode() + b"\n",
                                      capture_output=True, timeout=10)
            self.assertNotEqual(publish().returncode, 0)
            import fcntl
            with (base / "operation.lock").open("a") as owner:
                fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
                (attempt / "receipt.json").write_bytes(original + b" ")
                self.assertNotEqual(publish().returncode, 0)
                self.assertFalse((attempt / "terminal.json").exists())
                (attempt / "receipt.json").write_bytes(original)
                # The marker survives owner loss. Publishing after that point
                # would falsely attest a successful start to the next reader.
                with subprocess.Popen(
                    ["bash", "-euo", "pipefail", "-c", script.replace("/control", directory)],
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                ) as child:
                    self.assertEqual(child.stdout.readline(), b"READY\n")
                    child.stdin.write(b"BEGIN\n")
                    child.stdin.flush()
                    self.assertEqual(child.stdout.readline(), b"OBSERVING\n")
                    fcntl.flock(owner, fcntl.LOCK_UN)
                    output, err = child.communicate(b"COMMIT " + rec.digest(data).encode() + b"\n", timeout=10)
                    self.assertEqual(child.returncode, 72, (output, err))
                    self.assertNotIn(b"COMMITTED", output)
                self.assertEqual((attempt / "receipt.json").read_bytes(), original)
                for path in (attempt / "terminal.json", base / "development/verified.json",
                             base / "development/current.json"):
                    self.assertFalse(path.exists())
                fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
                result = publish()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, b"READY\nOBSERVING\nCOMMITTED\n")
                for path in (attempt / "receipt.json", attempt / "terminal.json",
                             base / "development/verified.json", base / "development/current.json"):
                    self.assertEqual(path.read_bytes(), data)
                self.assertEqual((base / "active").read_text(), token + "\n")

    def test_only_finish_can_confirm_success(self):
        fn = Mock()
        claim = Mock()
        claim.poll.return_value = None
        with self.assertRaises(BuildControlError):
            watch.finish_verified(fn, self.receipt, claim)
        fn.side_effect = lambda: self.receipt.update(state="succeeded")
        claim.poll.return_value = 1
        with self.assertRaises(BuildControlError):
            watch.finish_verified(fn, self.receipt, claim)
        claim.poll.return_value = None
        watch.finish_verified(fn, self.receipt, claim)


if __name__ == "__main__":
    unittest.main()
