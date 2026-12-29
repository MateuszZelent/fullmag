"""Verify the authenticated bridge transition without changing Docker or history."""
from __future__ import annotations

from pathlib import Path
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docker_volume_container_recovery as r
import docker_volume_network_failure_reconcile as journal
import docker_container_recovery_network as retry


class ReconciledNetworkTests(unittest.TestCase):
    def setUp(self):
        self.control = SimpleNamespace(project="fullmag-test", volume="control")
        self.network = "fullmag-net-a"
        self.request = "e87af290-dc69-4d62-a8a3-eb6dc67c7861"
        self.auth = dict(schema_version=r.ABRUPT_OPERATOR_SCHEMA, request_id=self.request, development_attempt="a"*32)
        self.compose = {"networks": {"fullmag": {"name": self.network,"driver": "bridge",
                        "ipam": {"driver": "default", "config": [{"subnet": "10.0.10.0/28"}]}}}}
        self.token = "b"*32
        self.original = {"error": "\n".join([
            "Network fullmag-net-a Removing", "Network fullmag-net-a Removed",
            "Network fullmag-net-a Creating",
            "Network fullmag-net-a failed to create network fullmag-net-a: Error response from daemon: "+journal.POOL_ERROR,
            "failed to create network fullmag-net-a: Error response from daemon: "+journal.POOL_ERROR,
        ])}
        self.root = "development/attempts/" + self.token
        self.prefix = r.RECOVERY_RELATIVE_ROOT + "/" + self.request + "/"
        self.retained = {self.prefix+"absence.json": r._sha256(b"absence")}
        self.history = {"schema": "fullmag.docker-container-recovery-network-failure-history.v1",
                        "request_id": self.request, "failed_attempt": self.token, "previous_attempt": "a"*32,
                        "network_name": self.network, "historical_network_state": "empty",
                        "network_absence_confirmed": True, "retained_records": self.retained}
        self.proof = {"schema": journal.SCHEMA, "attempt": self.token, "state": "failed-confirmed",
                      "compose_project": self.control.project, "engine_id": "engine", "network_name": self.network,
                      "original_receipt_sha256": r._sha256(r._canonical(self.original)),
                      "compose_sha256": "2"*64, "retained_history": self.history}
        self.absence = dict(network_state="empty")
        self.populate()

    def populate(self):
        proof = r._canonical(self.proof)
        terminal = {"schema": "fullmag.docker-build-operation.v1", "attempt": self.token,
                    "phase": "development", "state": "failed-confirmed",
                    "compose_project": self.control.project, "control_volume": self.control.volume,
                    "container_recovery": {"request_id":self.request},
                    "recovery_absence_sha256":r._sha256(b"absence"),
                    "reconciliation": {"schema":journal.SCHEMA, "state":"failed-confirmed",
                        "original_receipt_sha256": self.proof["original_receipt_sha256"],
                        "resource_policy":"retained", "compose_sha256": "2"*64,
                        "proof_sha256": r._sha256(proof)}}
        raw = r._canonical(terminal)
        self.pin = {"attempt": self.token, "terminal_sha256": r._sha256(raw)}
        self.files = {self.root+"/terminal.json":raw, self.root+"/receipt.json":raw,
                      self.root+"/reconciliation/result.json":raw,
                      self.root+"/reconciliation/network-failure-proof.json":proof,
                      self.root+"/unknown-receipt.json":r._canonical(self.original)}

    def verify(self, state="absent"):
        with patch.object(r, "_control_bytes", side_effect=lambda _, p: self.files[p]), \
                patch.object(r, "_docker_engine_id", return_value="engine"):
            retry.verify(self.control, self.auth, self.compose, self.network, self.absence, b"absence", state, self.pin)

    def test_requires_explicit_paired_operator_pins(self):
        self.assertIsNone(retry.pins(SimpleNamespace()))
        a = SimpleNamespace(recovery_network_failure_attempt=self.token)
        with self.assertRaises(r.ContainerRecoveryError):
            retry.pins(a)
        a.recovery_network_failure_sha256 = self.pin["terminal_sha256"]
        self.assertEqual(retry.pins(a), self.pin)
        a.recovery_network_failure_attempt = "../file"
        with self.assertRaises(r.ContainerRecoveryError):
            retry.pins(a)

    def test_confirms_only_the_pinned_removed_bridge(self):
        self.verify()
        with self.assertRaises(r.ContainerRecoveryError):
            self.verify("empty")
        self.absence["network_state"]="absent"
        with self.assertRaises(r.ContainerRecoveryError):
            self.verify()

    def test_stale_proof_or_foreign_identity_cannot_authorize_retry(self):
        for key in list(self.files):
            with self.subTest(path=key):
                self.files[key]+=b" "
                with self.assertRaises(r.ContainerRecoveryError):
                    self.verify()
                self.populate()
        for key, value in [("network_absence_confirmed",False), ("request_id","other"),
                           ("historical_network_state","absent"), ("previous_attempt","c"*32),
                           ("failed_attempt","d"*32), ("network_name","other"), ("retained_records",{})]:
            with self.subTest(key=key):
                old = self.history[key]
                self.history[key] = value
                self.populate()
                with self.assertRaises(r.ContainerRecoveryError):
                    self.verify()
                self.history[key] = old

    def test_no_retry_for_default_network_another_engine_or_plain_stop(self):
        self.compose["networks"]["fullmag"]["ipam"]["config"]=[]
        with self.assertRaises(r.ContainerRecoveryError):
            self.verify()
        self.setUp()
        self.proof["engine_id"]="other"
        self.populate()
        with self.assertRaises(r.ContainerRecoveryError):
            self.verify()
        self.setUp()
        self.auth["schema_version"]=r.OPERATOR_AUTHORIZATION_SCHEMA
        with self.assertRaises(r.ContainerRecoveryError):
            self.verify()

    def test_a_missing_remove_or_different_failure_is_not_an_authorization(self):
        for error in ("\n".join(self.original["error"].splitlines()[2:]), "network unavailable"):
            self.original["error"] = error
            self.proof["original_receipt_sha256"] = r._sha256(r._canonical(self.original))
            self.populate()
            with self.assertRaises(r.ContainerRecoveryError):
                self.verify()
