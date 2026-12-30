"""Host-side validation of the package measurement command and receipts."""
import io
import json
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import docker_volume_cache_maintenance as maintenance


class TrialReceiptTests(unittest.TestCase):
    def test_backfill_only_mounts_the_existing_attested_package_store(self):
        import docker_shared_build_storage as shared
        key = "a" * 64
        project = "project"
        name = shared.shared_volume_names(project)[shared.PACKAGE_ROLE]
        env = shared.initializer_environment(key)
        env["FULLMAG_SHARED_BACKEND_VOLUME"] = name
        image = "sha256:" + "d"*64
        document = {"services": {"backend": {"environment": env, "image": image}}}
        volume = {"Driver": "local", "Name": name, "Scope": "local", "Options": {},
                  "Labels": shared.shared_volume_labels(project, shared.PACKAGE_ROLE),
                  "Mountpoint": "/var/lib/docker/volumes/" + name + "/_data"}
        proof = {"schema": "fullmag.shared-maintenance-initializer.v1", "state": "ready",
                 "unit_key": key, "owner_uid": shared.OWNER_UID, "owner_gid": shared.OWNER_GID}
        control = SimpleNamespace(image="base", helper_args=Mock(
            return_value=["docker", "run", "--entrypoint", "/bin/bash", "base", "program"]))
        inspect = SimpleNamespace(stdout=json.dumps([volume]).encode())
        executed = SimpleNamespace(returncode=0, stdout=json.dumps(proof).encode())
        with patch.object(maintenance, "docker_capture", return_value=inspect) as capture, \
                patch.object(maintenance, "bounded_capture", return_value=executed) as run:
            with patch.dict(env, FULLMAG_SHARED_BACKEND_VOLUME="foreign"):
                with self.assertRaises(maintenance.BuildControlError):
                    maintenance.prepare_metadata(control, document, project)
            with patch.object(inspect, "stdout", b"[]"):
                with self.assertRaises(maintenance.BuildControlError):
                    maintenance.prepare_metadata(control, document, project)
            run.assert_not_called()
            self.assertEqual(maintenance.prepare_metadata(control, document, project), proof)
            capture.assert_called_with("volume", "inspect", name)
            command, = run.call_args.args
            self.assertEqual(command.count("--mount"), 1)
            self.assertIn("src=" + name + ",", command[command.index("--mount") + 1])
            self.assertIn(image, command)
            self.assertTrue(control.helper_args.call_args.args[0].endswith(" --maintenance-only"))

    def test_disconnect_preserves_operation_and_blocks_a_false_success(self):
        operation = {"receipt": {}, "logger": SimpleNamespace(stdin=io.BytesIO())}
        proc = SimpleNamespace(stdout=io.BytesIO(b"unconfirmed"), wait=lambda: 75)
        with patch.object(maintenance, "docker_argv", return_value=["docker", "exec"]), \
                patch.object(maintenance.subprocess, "Popen", return_value=proc), \
                self.assertRaises(maintenance.ControlOutcomeUnknown):
            maintenance.run_guest_maintenance(operation, "a"*64)
        self.assertTrue(operation["daemon_pending"])

    def perform(self, result, profile="candidate-zlib-v1", code=0):
        marker = ("\nFULLMAG_QA_EXIT=" + "a"*32 + f":{code}\n").encode()
        proc = SimpleNamespace(stdout=io.BytesIO(json.dumps(result).encode() + marker), wait=lambda: code)
        operation = {"receipt": {}, "logger": SimpleNamespace(stdin=io.BytesIO())}
        with patch.object(maintenance, "docker_argv", return_value=["docker", "exec"]), \
                patch.object(maintenance, "uuid4", return_value=SimpleNamespace(hex="a"*32)), \
                patch.object(maintenance.subprocess, "Popen", return_value=proc) as start:
            report = maintenance.run_guest_maintenance(operation, "a"*64, trial=profile)
            self.assertEqual(start.call_args.args[0][-3:], ["measure-package", "--profile", profile])
        self.assertFalse(operation["daemon_pending"])
        return report

    def test_receipt_requires_unpublished_trial_and_exact_pins(self):
        proof = {"schema": "fullmag.dev-package-trial.v1", "state": "measured", "published": False,
                 "strategy": "candidate-zlib", "source_receipt_sha256": "a"*64, "qualification": "NOT VERIFIED"}
        self.assertEqual(self.perform(proof), proof)
        for key, bad in (("schema", "other"), ("state", "succeeded"), ("published", True),
                         ("strategy", "baseline"), ("source_receipt_sha256", "a"), ("qualification", "verified")):
            with self.subTest(key=key), self.assertRaises(maintenance.BuildControlError):
                self.perform({**proof, key: bad})
        with self.assertRaises(maintenance.BuildControlError):
            self.perform(proof, profile="arbitrary")

    def test_contention_and_failure_have_distinct_outcomes(self):
        self.assertEqual(self.perform(None, code=75)["state"], "deferred-busy")
        with self.assertRaises(maintenance.BuildControlError):
            self.perform(None, code=2)


if __name__ == "__main__":
    unittest.main()
