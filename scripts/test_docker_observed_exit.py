"""An observed v4 exit is not authority for the v3 interruption protocol."""
import copy
import json
from pathlib import Path
import unittest

import docker_dev_recovery_build as repair
import docker_volume_claimed_interruption as claims
from test_docker_claimed_build import fixture, raw, sha


def observed():
    _, ledger, initial = fixture()
    docs = {key: json.loads(value) for key, value in initial.items()}
    slot = docs["supervisor_slot"]
    slot.update(schema_version="fullmag.accepted_worker_supervisor_slot.v4")
    lease = docs["lease"]
    lease.update(heartbeat_sequence=3, heartbeat_at="now", host_launch_binding={
        "runtime_generation_sha256": ledger["reservations"][0]["runtime_generation_sha256"]})
    started = docs["started"]["identity"]
    inbox = docs["inbox"]["payload"]
    inbox["applied"] = [dict(claim=inbox["claim"], sequence=n, command={"kind": kind})
                        for n, kind in enumerate(("prepare", "start", "heartbeat"), 1)]
    docs["inbox"]["payload_sha256"] = sha(inbox)
    common = dict(owner_sha256=sha(slot), supervisor_process_id=slot["process_id"],
                  supervisor_start_token=slot["process_start_token"],
                  process_id=99, process_start_token="linux-starttime-123",
                  claim=started["claim"], lease=dict(lease, heartbeat_sequence=0, heartbeat_at="then"),
                  slot_device=1, slot_inode=2, boot_id="example",
                  pid_namespace="pid:[1]", cgroup_namespace="cgroup:[2]", mount_namespace="mnt:[3]",
                  worker_cgroup_root_path="/opt/fullmag/worker-cgroup",
                  worker_cgroup_path="/opt/fullmag/worker-cgroup/fullmag-worker-12345678-1234-1234-1234-123456789abc",
                  worker_cgroup_identity=[25, 99], worker_cgroup_root_identity=[25, 98])
    docs["worker_identity"] = dict(common, schema_version="fullmag.accepted_worker_process_identity.v1",
                                   observed_at="earlier")
    docs["observation"] = dict(common, schema_version="fullmag.accepted_worker_exit_observation.v1",
                               unix_wait_status=256, timed_out=False, stop_requested=False,
                               control_failure_reason=None, observed_at="later")
    docs["cleanup"] = dict(schema_version="fullmag.accepted_worker_tree_cleanup.v1",
                           raw_sha256=sha(docs["observation"]), owner_sha256=sha(slot),
                           slot_device=1, slot_inode=2, confirmed_at="last")
    return ledger, docs


def collect(ledger, docs, *, v4=True):
    return claims.make_build_pin(ledger, {k: Path("/exact") / k for k in docs},
                                 {k: raw(v) for k, v in docs.items()},
                                 "run-one", "task-one", observed_exit=v4)


class ObservedBuildTests(unittest.TestCase):
    def test_explicit_mode_keeps_the_complete_claim_and_does_not_change_it(self):
        ledger, docs = observed()
        original = copy.deepcopy((ledger, docs))
        pin = collect(ledger, docs)
        self.assertEqual(pin["schema_version"], "fullmag.observed-worker-build-pin.v1")
        self.assertEqual(set(pin["files"]), set(docs))
        self.assertEqual(original, (ledger, docs))
        encoded = {k: raw(v) for k, v in docs.items()}
        with self.assertRaises(ValueError):
            repair.validate_claimed_build_snapshot(pin, ledger, encoded)
        with self.assertRaises(ValueError):
            collect(ledger, docs, v4=False)
        for key in docs:
            with self.subTest(key=key), self.assertRaises(ValueError):
                repair.validate_claimed_build_snapshot(pin, ledger, dict(encoded, **{key: encoded[key] + b" "}),
                                                       observed_exit=True)

    def test_missing_extra_and_legacy_evidence_refused(self):
        for key in ("worker_identity", "cleanup", "observation", "extra", "legacy"):
            ledger, docs = observed()
            if key == "extra":
                docs["extra"] = {}
            elif key == "legacy":
                docs["supervisor_slot"]["schema_version"] = "fullmag.accepted_worker_supervisor_slot.v3"
            else:
                del docs[key]
            with self.subTest(key=key), self.assertRaises(ValueError):
                collect(ledger, docs)

    def test_even_rehashed_unrelated_or_inconclusive_exit_is_rejected(self):
        for role, name, value in (
            ("observation", "unix_wait_status", 0), ("observation", "unix_wait_status", 9),
            ("observation", "unix_wait_status", 0x10000), ("observation", "timed_out", True),
            ("observation", "stop_requested", True), ("observation", "control_failure_reason", "unknown"),
            ("cleanup", "raw_sha256", "9" * 64), ("cleanup", "slot_inode", 3),
            ("cleanup", "owner_sha256", "3" * 64), ("worker_identity", "pid_namespace", "pid:[2]"),
            ("worker_identity", "process_id", 202), ("worker_identity", "claim", {}),
            ("both", "lease", {}), ("both", "claim", {}), ("both", "supervisor_process_id", 15),
            ("both", "supervisor_start_token", "foreign"), ("both", "owner_sha256", "4" * 64),
            ("both", "process_id", 0), ("both", "slot_inode", 9),
        ):
            ledger, docs = observed()
            for item in (("worker_identity", "observation") if role == "both" else (role,)):
                docs[item][name] = value
            if role != "cleanup":
                docs["cleanup"]["raw_sha256"] = sha(docs["observation"])
            with self.subTest(role=role, key=name, value=value), self.assertRaises(ValueError):
                collect(ledger, docs)

    def test_pending_or_multiple_starts_refused(self):
        for mode in ("pending", "none", "wrong", "twice"):
            ledger, docs = observed()
            inbox = docs["inbox"]["payload"]
            start = inbox["applied"][1]
            if mode == "pending":
                inbox["pending"] = start
            elif mode == "none":
                inbox["applied"].remove(start)
            elif mode == "wrong":
                start["sequence"] = 4
            else:
                inbox["applied"].append(start)
            docs["inbox"]["payload_sha256"] = sha(inbox)
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                collect(ledger, docs)

    def test_embedded_controllers_validate_the_same_payload(self):
        for source in (claims.collector_code(), repair.inside_code(), repair.inside_code(True)):
            compile(source, "<controller>", "exec")
            self.assertIn("fullmag.observed-worker-build-pin.v1", source)
            self.assertIn("worker-exit-observation.v1.json", source)
            self.assertIn("worker-tree-cleanup.v1.json", source)
