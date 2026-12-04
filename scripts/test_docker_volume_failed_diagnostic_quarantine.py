from __future__ import annotations

import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import types
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from docker_build_control import BuildControlError, canonical
import docker_control_namespace as control_namespace
import docker_volume_dev as volume_dev
import docker_volume_failed_diagnostic_quarantine as recovery


def _sha(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


class QualificationTests(unittest.TestCase):
    def test_empty_store_accepts_runtime_services_only_and_rejects_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Path(tmp) / "session-store"
            (store / "runtime-services").mkdir(parents=True)
            snapshot = recovery._inspect_empty_store(store)
            self.assertEqual(snapshot, {"directories": ["runtime-services"], "files": {}})

            (store / "WRITER.lock").write_bytes(b"")
            with self.assertRaisesRegex(BuildControlError, "not empty"):
                recovery._inspect_empty_store(store)

    def test_empty_store_rejects_unapproved_directory_or_symlink(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Path(tmp) / "session-store"
            (store / "unexpected").mkdir(parents=True)
            with self.assertRaisesRegex(BuildControlError, "unapproved directory"):
                recovery._inspect_empty_store(store)

            (store / "unexpected").rmdir()
            target = Path(tmp) / "outside"
            target.mkdir()
            (store / "runtime-services").symlink_to(target)
            with self.assertRaisesRegex(BuildControlError, "linked"):
                recovery._inspect_empty_store(store)

    def test_stopped_container_validation_enforces_exit_and_isolation(self):
        cid = "a" * 64
        img = "sha256:" + "b" * 64
        base = {
            "Id": cid,
            "Image": img,
            "RestartCount": 0,
            "State": {
                "Status": "exited",
                "Running": False,
                "Paused": False,
                "Restarting": False,
                "Dead": False,
                "OOMKilled": False,
                "Pid": 0,
                "ExitCode": 255,
                "StartedAt": "2026-11-24T12:50:09Z",
                "FinishedAt": "2026-11-25T10:00:00Z",
            },
            "Config": {
                "Labels": {
                    "com.docker.compose.project": "fullmag-master",
                    "com.docker.compose.service": "backend",
                }
            },
            "HostConfig": {"PidMode": "", "IpcMode": "private", "Privileged": False, "NetworkMode": "fullmag-master_fullmag"},
            "Mounts": [],
            "NetworkSettings": {"Networks": {"fullmag-master_fullmag": {}}},
        }
        recovery._validate_stopped_diagnostic_container(
            base, container_id=cid, service="backend", project="fullmag-master", image_id=img
        )

        diag_exit_one = json.loads(json.dumps(base))
        diag_exit_one["State"]["ExitCode"] = 1
        recovery._validate_stopped_diagnostic_container(
            diag_exit_one, container_id=cid, service="backend", project="fullmag-master", image_id=img
        )

        running = json.loads(json.dumps(base))
        running["State"]["Running"] = True
        with self.assertRaises(BuildControlError):
            recovery._validate_stopped_diagnostic_container(
                running, container_id=cid, service="backend", project="fullmag-master", image_id=img
            )

        restarted = json.loads(json.dumps(base))
        restarted["RestartCount"] = 1
        with self.assertRaises(BuildControlError):
            recovery._validate_stopped_diagnostic_container(
                restarted, container_id=cid, service="backend", project="fullmag-master", image_id=img
            )

        bad_exit = json.loads(json.dumps(base))
        bad_exit["State"]["ExitCode"] = 137
        with self.assertRaises(BuildControlError):
            recovery._validate_stopped_diagnostic_container(
                bad_exit, container_id=cid, service="backend", project="fullmag-master", image_id=img
            )

    def test_plan_confirmation_and_replay_guard(self):
        plan = {"schema": recovery.SCHEMA, "recovery_id": "1" * 32}
        expected = _sha(canonical(plan))
        recovery.require_plan(expected, plan)
        with self.assertRaises(BuildControlError):
            recovery.require_plan("0" * 64, plan)
        with self.assertRaises(BuildControlError):
            recovery.require_plan(None, plan)

        receipt = {"old_request_id": None, "retired_request_ids": ["req-1"]}
        recovery.assert_no_replay(receipt, "req-2")
        with self.assertRaises(BuildControlError):
            recovery.assert_no_replay(receipt, "req-1")

    def test_root_ledger_binding_accepts_private_ledger_subpath(self):
        compose = {
            "volumes": {"group-ledger": {"external": True, "name": "fullmag-build-control-fullmag-master-test"}},
            "services": {
                "backend": {
                    "volumes": [
                        {
                            "type": "volume",
                            "source": "group-ledger",
                            "target": "/host-ledger",
                            "volume": {"nocopy": True, "subpath": "private/ledger"},
                        }
                    ]
                }
            },
        }
        control = types.SimpleNamespace(namespace="")
        volume, mount = recovery._ledger_binding(compose, control)
        self.assertEqual(volume, "fullmag-build-control-fullmag-master-test")
        self.assertIn("volume-subpath=private/ledger", mount)


class TransactionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "control"
        self.store = Path(self.temp.name) / "store"
        self.ledger = Path(self.temp.name) / "ledger"
        self.recovery_id = "2" * 32
        self.attempt = "a" * 32
        self.new_ns = "namespaces/" + self.recovery_id

        runtime = self.root / "runtime-control/runtime-services"
        dev_dir = self.root / "development/attempts" / self.attempt
        runtime.mkdir(parents=True)
        dev_dir.mkdir(parents=True)
        (self.store / "runtime-services").mkdir(parents=True)
        (self.ledger / "ledger").mkdir(parents=True)

        for lock_path in (
            self.root / "operation.lock",
            runtime / "OWNER.lock",
            runtime / "LAUNCH.lock",
            runtime / "STARTUP-GATE.lock",
            self.ledger / "ledger/WRITER.lock",
            self.ledger / "ledger/HOST_INVENTORY_OWNER.lock",
        ):
            lock_path.write_bytes(b"")

        term_bytes = b'{"state":"failed-confirmed"}\n'
        compose_bytes = b'{"name":"fullmag-master"}\n'
        owner_bytes = b'{"state":"unknown"}\n'
        ledger_bytes = b'{"schema_version":"host_resource_ledger.v4","reservations":[{"state":"committed"}]}\n'
        writer_bytes = b'{"schema":"fullmag.writer.v1","released":true}\n'

        (self.root / "development/current.json").write_bytes(term_bytes)
        (dev_dir / "terminal.json").write_bytes(term_bytes)
        (dev_dir / "compose.json").write_bytes(compose_bytes)
        (runtime / "OWNER.json").write_bytes(owner_bytes)
        (self.ledger / "ledger/HOST_RESOURCE_LEDGER.json").write_bytes(ledger_bytes)
        (self.ledger / "ledger/WRITER.owner.json").write_bytes(writer_bytes)

        self.plan = {
            "schema": recovery.SCHEMA,
            "state": recovery.STATE,
            "scope": recovery.SCOPE,
            "recovery_id": self.recovery_id,
            "namespace": self.new_ns,
            "previous_namespace": "",
            "compose_project": "fullmag-master",
            "control_volume": "fullmag-build-control-fullmag-master-test",
            "source_project_id": "proj-1",
            "source_worktree_id": "wt-1",
            "development_attempt": self.attempt,
            "config_sha256": _sha(compose_bytes),
            "helper_image_id": "sha256:" + "c" * 64,
            "retained_store_snapshot": {"directories": ["runtime-services"], "files": {}},
            "ledger_volume": "fullmag-build-control-fullmag-master-test",
            "ledger_subpath": "private/ledger",
            "ledger_evidence": {
                "present": True,
                "ledger_sha256": _sha(ledger_bytes),
                "writer_owner_sha256": _sha(writer_bytes),
                "reservation_count": 1,
                "reservation_states": ["committed"],
            },
            "control_pins": {
                "namespaces/current.json": None,
                "active": None,
                "activation/unresolved.json": None,
                "development/current.json": _sha(term_bytes),
                f"development/attempts/{self.attempt}/terminal.json": _sha(term_bytes),
                f"development/attempts/{self.attempt}/compose.json": _sha(compose_bytes),
                "runtime-control/runtime-services/OWNER.json": _sha(owner_bytes),
            },
            "containers": {
                "backend": {"id": "b" * 64},
                "frontend": {"id": "f" * 64},
            },
            "native_owner_drained": False,
            "data_preserved": True,
            "allow_old_request_replay": False,
            "allow_new_requests": True,
            "old_request_id": None,
            "retired_request_ids": [],
        }
        self.script = (
            recovery.TRANSACTION
            .replace("P('/control')", "P(" + repr(str(self.root)) + ")")
            .replace("P('/store')", "P(" + repr(str(self.store)) + ")")
            .replace("P('/ledger')", "P(" + repr(str(self.ledger)) + ")")
        )

    def execute(self, commands: bytes = b"ABORT\n", *, resume: bool = False, registry_sha: str | None = None):
        payload = {"plan": self.plan, "resume": resume, "registry_sha256": registry_sha}
        return subprocess.run(
            [sys.executable, "-B", "-u", "-c", self.script],
            input=canonical(payload) + b"\n" + commands,
            capture_output=True,
            timeout=10,
        )

    def test_preview_acquires_locks_without_mutating_control_root(self):
        result = self.execute(b"ABORT\n")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, b"LOCKED\n")
        self.assertFalse((self.root / "namespaces/current.json").exists())
        self.assertFalse((self.root / self.new_ns).exists())

    def test_publish_preserves_root_records_and_links_operation_lock(self):
        result = self.execute(b"PUBLISH\nRELEASE\n")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, b"LOCKED\nPUBLISHED\nRELEASED\n")
        self.assertTrue((self.root / "namespaces/current.json").is_file())
        self.assertTrue(os.path.samefile(self.root / "operation.lock", self.root / self.new_ns / "operation.lock"))
        self.assertEqual(
            (self.root / "runtime-control/runtime-services/OWNER.json").read_bytes(),
            b'{"state":"unknown"}\n',
        )
        self.assertTrue((self.root / "namespace-recovery" / self.recovery_id / "removed-containers.json").is_file())

    def test_refuses_when_store_gains_file_or_owner_lock_held(self):
        (self.store / "WRITER.lock").write_bytes(b"active")
        result = self.execute(b"PUBLISH\nRELEASE\n")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "namespaces/current.json").exists())
        (self.store / "WRITER.lock").unlink()

        with (self.root / "runtime-control/runtime-services/OWNER.lock").open("rb") as fd:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result = self.execute(b"PUBLISH\nRELEASE\n")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "namespaces/current.json").exists())

    def test_refuses_on_pin_drift_or_active_lease(self):
        (self.root / "active").write_bytes(b"other-op\n")
        result = self.execute(b"PUBLISH\nRELEASE\n")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / "namespaces/current.json").exists())

    def test_resume_completes_after_publish_interruption(self):
        interrupted = self.execute(b"PUBLISH\n")
        self.assertNotEqual(interrupted.returncode, 0)
        self.assertTrue((self.root / "namespaces/current.json").is_file())
        reg_sha = _sha((self.root / "namespaces/current.json").read_bytes())

        resumed = self.execute(b"PUBLISH\nRELEASE\n", resume=True, registry_sha=reg_sha)
        self.assertEqual(resumed.returncode, 0, resumed.stderr)
        self.assertEqual(resumed.stdout, b"LOCKED\nPUBLISHED\nRELEASED\n")
        self.assertTrue((self.root / "namespace-recovery" / self.recovery_id / "removed-containers.json").is_file())


class NamespaceResolutionAndLedgerTests(unittest.TestCase):
    def _fixture(self):
        token = "3" * 32
        attempt = "4" * 32
        term_raw = b'{"state":"failed-confirmed"}\n'
        comp_raw = b'{"name":"fullmag-master"}\n'
        receipt = {
            "schema": recovery.SCHEMA,
            "state": recovery.STATE,
            "scope": recovery.SCOPE,
            "recovery_id": token,
            "namespace": "namespaces/" + token,
            "previous_namespace": "",
            "compose_project": "fullmag-master",
            "control_volume": "vol-master",
            "source_project_id": "proj-1",
            "source_worktree_id": "wt-1",
            "development_attempt": attempt,
            "config_sha256": _sha(comp_raw),
            "helper_image_id": "sha256:" + "d" * 64,
            "retained_store_snapshot": {"directories": ["runtime-services"], "files": {}},
            "ledger_volume": "vol-master",
            "ledger_subpath": "private/ledger",
            "control_pins": {
                "namespaces/current.json": None,
                "active": None,
                "activation/unresolved.json": None,
                "development/current.json": _sha(term_raw),
                f"development/attempts/{attempt}/terminal.json": _sha(term_raw),
                f"development/attempts/{attempt}/compose.json": _sha(comp_raw),
            },
            "native_owner_drained": False,
            "data_preserved": True,
            "allow_old_request_replay": False,
            "allow_new_requests": True,
            "old_request_id": None,
            "retired_request_ids": ["retired-req"],
        }
        registry = {
            "schema": control_namespace.REGISTRY_SCHEMA,
            "recovery_id": token,
            "namespace": "namespaces/" + token,
            "receipt_path": f"namespace-recovery/{token}/terminal.json",
            "receipt_sha256": _sha(canonical(receipt) + b"\n"),
            "compose_project": "fullmag-master",
            "control_volume": "vol-master",
            "source_project_id": "proj-1",
            "source_worktree_id": "wt-1",
        }
        registry_raw = canonical(registry)
        observed = {
            "active": None,
            "activation/unresolved.json": None,
            "development/current.json": term_raw,
            f"development/attempts/{attempt}/terminal.json": term_raw,
            f"development/attempts/{attempt}/compose.json": comp_raw,
        }
        control = types.SimpleNamespace(
            project="fullmag-master",
            volume="vol-master",
            identity={"project_id": "proj-1", "worktree_id": "wt-1"},
            namespace="",
            namespace_registry=None,
            namespace_registry_sha256=None,
        )
        return control, registry, registry_raw, receipt, observed

    def test_resolve_and_activation_and_ledger_binding(self):
        control, registry, registry_raw, receipt, observed = self._fixture()
        with patch.object(recovery, "_documents", return_value=observed), patch.object(
            recovery, "_control_raw", return_value=registry_raw
        ):
            recovery.resolve_failed_diagnostic_namespace(control, registry, registry_raw, receipt)

        self.assertEqual(control.namespace, "namespaces/" + "3" * 32)
        self.assertEqual(control.namespace_registry_sha256, _sha(registry_raw))

        control_namespace.assert_namespace_activation(control, "fresh-req")
        with self.assertRaises(BuildControlError):
            control_namespace.assert_namespace_activation(control, "retired-req")

        token = volume_dev._empty_stopped_namespace_ledger_generation(control)
        self.assertEqual(token, "3" * 32)
        volume_dev._validate_empty_quarantine_ledger_volume(control, token, control.volume)

        # Tampering the old subpath to match the new namespace subpath must fail closed.
        control.namespace_registry["retirement"]["ledger_subpath"] = control.namespace + "/private/ledger"
        with self.assertRaises(BuildControlError):
            volume_dev._validate_empty_quarantine_ledger_volume(control, token, control.volume)

    def test_resolve_rejects_drifted_root_pin(self):
        control, registry, registry_raw, receipt, observed = self._fixture()
        observed["development/current.json"] = b'{"state":"tampered"}\n'
        with patch.object(recovery, "_documents", return_value=observed), patch.object(
            recovery, "_control_raw", return_value=registry_raw
        ):
            with self.assertRaisesRegex(BuildControlError, "evidence changed"):
                recovery.resolve_failed_diagnostic_namespace(control, registry, registry_raw, receipt)

    def test_namespaced_private_group_second_attempt_skips_legacy_relocation(self):
        import docker_group_ledger_relocation as relocation

        attempt = "5" * 32
        daemon_sha = "6" * 64
        docs = {
            "development/verified.json": None,
            "development/current.json": {
                "attempt": attempt,
                "state": "failed-confirmed",
                "ledger_profile": "group-ledger-v1",
            },
            f"development/attempts/{attempt}/group-ledger.json": {
                "schema": "fullmag.docker-group-ledger.v1",
                "compose_project": "fullmag-master",
                "daemon_id_sha256": daemon_sha,
                "volume_name": "vol-master",
            },
            "group-ledger-relocation/current.json": None,
        }
        control = types.SimpleNamespace(
            project="fullmag-master",
            volume="vol-master",
            namespace="namespaces/" + "3" * 32,
            read=lambda rel, optional=False: docs.get(rel),
        )
        relocation.admit_migrated_ledger(control, {}, daemon_sha)

        # Must still fail closed if a non-root namespace somehow has a relocation pointer.
        docs["group-ledger-relocation/current.json"] = {"phase": "group-ledger-relocation"}
        with self.assertRaisesRegex(BuildControlError, "original root namespace"):
            relocation.admit_migrated_ledger(control, {}, daemon_sha)

        # Failed pre-container first attempt in a fresh namespace without group-ledger.json is allowed.
        docs["group-ledger-relocation/current.json"] = None
        docs[f"development/attempts/{attempt}/group-ledger.json"] = None
        docs["development/current.json"]["private_group_storage"] = "group-volume-v1"
        relocation.admit_migrated_ledger(control, {}, daemon_sha)

        # If a container was created, missing group-ledger.json must still fail closed.
        docs["development/current.json"]["backend_container"] = "b" * 64
        with self.assertRaisesRegex(BuildControlError, "Previous group ledger record is missing"):
            relocation.admit_migrated_ledger(control, {}, daemon_sha)

    def test_empty_store_allows_released_bootstrap_metadata_when_opted_in(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Path(tmp) / "session-store"
            (store / "runtime-services").mkdir(parents=True)
            (store / "scheduler_pools").mkdir(parents=True)
            (store / "runs").mkdir(parents=True)
            (store / "WRITER.lock").write_bytes(b"")
            (store / "WRITER.owner.json").write_bytes(
                canonical({"schema": "fullmag.writer.v1", "released": True}) + b"\n"
            )
            (store / "scheduler_pools" / "docker-all.compute.resources.json").write_bytes(
                canonical({"schema_version": "scheduler_resource_pool.v1"}) + b"\n"
            )
            (store / "scheduler_pools" / "docker-all.preparation.preparation-resources.json").write_bytes(
                canonical({"schema_version": "preparation_resource_pool.v1"}) + b"\n"
            )

            with self.assertRaisesRegex(BuildControlError, "not empty"):
                recovery._inspect_empty_store(store)

            snapshot = recovery._inspect_empty_store(store, allow_bootstrap_metadata=True)
            self.assertEqual(
                set(snapshot["files"]),
                {
                    "WRITER.lock",
                    "WRITER.owner.json",
                    "scheduler_pools/docker-all.compute.resources.json",
                    "scheduler_pools/docker-all.preparation.preparation-resources.json",
                },
            )
            self.assertEqual(recovery._validate_empty_store_snapshot(snapshot), snapshot)

            (store / "WRITER.owner.json").write_bytes(
                canonical({"schema": "fullmag.writer.v1", "released": False}) + b"\n"
            )
            with self.assertRaisesRegex(BuildControlError, "writer owner is still active"):
                recovery._inspect_empty_store(store, allow_bootstrap_metadata=True)

            (store / "WRITER.owner.json").write_bytes(
                canonical({"schema": "fullmag.writer.v1", "released": True}) + b"\n"
            )
            (store / "runs" / "unexpected.json").write_bytes(b"{}")
            with self.assertRaisesRegex(BuildControlError, "not empty"):
                recovery._inspect_empty_store(store, allow_bootstrap_metadata=True)

    def test_resolve_accepts_failed_resume_receipt_with_bootstrap_metadata_files(self):
        control, registry, registry_raw, receipt, observed = self._fixture()
        receipt["resume_attempt"] = "9" * 32
        receipt["retained_store_snapshot"]["files"] = {"WRITER.lock": "a" * 64}
        registry["receipt_sha256"] = _sha(canonical(receipt) + b"\n")
        registry_raw = canonical(registry)
        with patch.object(recovery, "_documents", return_value=observed), patch.object(
            recovery, "_control_raw", return_value=registry_raw
        ):
            recovery.resolve_failed_diagnostic_namespace(control, registry, registry_raw, receipt)
        self.assertEqual(control.namespace, "namespaces/" + "3" * 32)


if __name__ == "__main__":
    unittest.main()
