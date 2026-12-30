"""Host-side validation of the package measurement command and receipts."""
import io
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import docker_volume_cache_maintenance as maintenance


class TrialReceiptTests(unittest.TestCase):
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
