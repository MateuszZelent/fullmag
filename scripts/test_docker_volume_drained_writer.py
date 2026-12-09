"""Regression coverage for a retained, post-drain host ledger writer."""
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

import docker_volume_drained_writer as recovery
from docker_build_control import BuildControlError


class DrainedWriterEvidence(unittest.TestCase):
    def setUp(self):
        self.writer = {
            "schema": "fullmag.writer.v1", "host": "old-container", "pid": 42,
            "token": "b" * 32, "process_start_token": "a" * 32, "released": False,
            "acquired_at": "2026-12-09T15:22:30.528867694Z",
            "heartbeat_at": "2026-12-09T15:22:30.528867694Z",
        }
        self.store = dict(self.writer, released=True, token="c" * 32,
                          acquired_at="2026-12-09T15:22:28.152551493Z",
                          heartbeat_at="2026-12-09T15:22:29.192814594Z")
        self.owner = {"state": "drained", "host": self.writer["host"], "pid": 42,
                      "heartbeat_at": "2026-12-09T15:22:28.548176893Z"}
        self.raw = json.dumps(self.writer).encode()
        self.pin = hashlib.sha256(self.raw).hexdigest()

    def check(self, **overrides):
        args = dict(writer_raw=self.raw, store=self.store, owner=self.owner,
                    old_host="old-container", current_host="new-container",
                    writer_pin=self.pin, reservations=[], requested={"host_id": "same"},
                    policy={"host_id": "same"})
        recovery.validate_writer(**dict(args, **overrides))

    def test_confirms_same_process_after_its_terminal_session_write(self):
        self.check()

    def test_rejects_reused_pid_different_start_token_and_changed_bytes(self):
        with self.assertRaises(BuildControlError):
            self.check(store=dict(self.store, process_start_token="d" * 32))
        with self.assertRaises(BuildControlError):
            self.check(writer_raw=self.raw + b"\n")

    def test_rejects_active_store_wrong_namespace_reservations_and_policy_drift(self):
        for drift in ({"store": dict(self.store, released=False)}, {"current_host": "old-container"},
                      {"old_host": "other-container"}, {"reservations": [{"state": "released"}]},
                      {"requested": {"host_id": "foreign"}}, {"owner": dict(self.owner, state="ready")}):
            with self.subTest(drift=drift), self.assertRaises(BuildControlError):
                self.check(**drift)

    def test_rejects_write_before_terminal_transaction_and_historical_heartbeat_drift(self):
        for store in (dict(self.store, heartbeat_at=self.writer["acquired_at"]),
                      dict(self.store, acquired_at=self.writer["acquired_at"])):
            with self.subTest(store=store), self.assertRaises(BuildControlError):
                self.check(store=store)

    def test_orders_two_durable_writes_one_nanosecond_apart(self):
        store = dict(self.store, heartbeat_at="2026-12-09T15:22:30.528867693Z")
        self.check(store=store)

    @unittest.skipUnless(sys.platform.startswith("linux"), "native writer locks require Linux")
    def test_real_native_lock_probe_preserves_bytes_and_rejects_live_guards_or_runs(self):
        import fcntl
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            ledger = root / "host-ledger/ledger"
            previous = root / "previous-state/runs/docker-all/session-store"
            current = root / "state/runs/docker-all/session-store"
            ledger.mkdir(parents=True)
            native = root / "control/runtime-control/runtime-services"
            native.mkdir(parents=True)
            for name in ("OWNER.lock", "LAUNCH.lock", "STARTUP-GATE.lock"):
                (native / name).touch()
            for path in (previous, current):
                (path / "runs").mkdir(parents=True)
                (path / "WRITER.lock").touch()
                (path / "WRITER.owner.json").write_bytes(json.dumps(self.store).encode())
            writer = ledger / "WRITER.owner.json"
            writer.write_bytes(self.raw)
            for name in ("WRITER.lock", "HOST_INVENTORY_OWNER.lock"):
                (ledger / name).touch()
            (ledger / "HOST_RESOURCE_LEDGER.json").write_bytes(b'{"reservations":[]}')
            (ledger / "HOST_INVENTORY_OWNER.json").write_bytes(b'{}')
            program = recovery.LOCKED_PROBE
            for name in ("host-ledger", "previous-state", "state", "control"):
                program = program.replace('Path("/' + name + '/', 'Path("' + str(root / name) + '/')
            def execute():
                return subprocess.run([sys.executable, "-I", "-B", "-c", program],
                                      capture_output=True, timeout=5)
            passed = execute()
            self.assertEqual(passed.returncode, 0, passed.stderr)
            observation = json.loads(passed.stdout)
            self.assertEqual(observation["hashes"]["writer"], self.pin)
            for guard in (ledger / "WRITER.lock", ledger / "HOST_INVENTORY_OWNER.lock",
                          previous / "WRITER.lock", current / "WRITER.lock", native / "OWNER.lock",
                          native / "LAUNCH.lock", native / "STARTUP-GATE.lock"):
                with self.subTest(guard=guard), guard.open("rb") as held:
                    fcntl.flock(held, fcntl.LOCK_SH | fcntl.LOCK_NB)
                    self.assertNotEqual(execute().returncode, 0)
            (previous / "runs/run-retained").mkdir()
            self.assertNotEqual(execute().returncode, 0)
            self.assertEqual(writer.read_bytes(), self.raw)


    def test_archive_readback_checks_raw_private_and_native_bytes(self):
        token = "1" * 32
        names = {"group-ledger/WRITER.owner.json": "writer_sha256",
                 "group-ledger/HOST_RESOURCE_LEDGER.json": "ledger_sha256",
                 "group-ledger/HOST_INVENTORY_OWNER.json": "inventory_sha256",
                 "runtime-services/OWNER.json": "native_owner_sha256",
                 "runtime-service/process-tree.json": "native_process_sha256"}
        original = {"runtime-archives/" + token + "/" + rel: rel.encode() for rel in names}
        proof = {key: recovery.digest(rel.encode()) for rel, key in names.items()}
        control = Mock()
        control.read_bytes.side_effect = original.__getitem__
        recovery.verify_archive(control, token, proof)
        self.assertEqual(len(control.read_bytes.call_args_list), len(original))
        original["runtime-archives/" + token + "/group-ledger/WRITER.owner.json"] += b"\n"
        with self.assertRaisesRegex(BuildControlError, "archived bytes differ"):
            recovery.verify_archive(control, token, proof)

    def test_writer_pin_cannot_mix_with_scheduler_and_held_study_retirements(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        import docker_volume_dev as dev

        common = dict(fresh_state=True, drained_writer_stop_sha256="b" * 64)
        conflicts = [{"scheduler_timeout_stop": "a" * 32, "scheduler_timeout_stop_sha256": "c" * 64},
                     {"held_fem_study_plan_sha256": "d" * 64},
                     {"prepared_quarantine_sha256": "e" * 64}]
        for conflict in conflicts:
            args = SimpleNamespace(**common, **conflict)
            with self.subTest(conflict=conflict), patch.object(dev, "require_host") as host:
                with self.assertRaisesRegex(BuildControlError, "post-drain writer stop"):
                    dev.retire_stopped(args)
                host.assert_not_called()


if __name__ == "__main__":
    unittest.main()
