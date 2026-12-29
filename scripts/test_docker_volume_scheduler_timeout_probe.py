import copy
import hashlib
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import docker_volume_scheduler_timeout_probe as probe
from docker_build_control import BuildControlError


COMMIT = "a" * 40
SNAPSHOT = "b" * 64
IMAGE = "sha256:" + "f" * 64
LAUNCH = "11000000-1111-4111-8111-111111111111"
INSTANCE = "22000000-2222-4222-8222-222222222222"
STORE = "/state/runs/docker-all/session-store"


def process():
    return {
        "schema": "fullmag.docker-process-tree.v1", "state": "failed_outcome_retained",
        "api_pid": 72, "api_instance_id": INSTANCE, "api_diagnostic_only": True,
        "api_failure_fence": "/opt/fullmag/runtime-control/runtime-service/api-failure-" + "0" * 32 + ".json",
        "accepted_store": STORE, "qualification": "NOT VERIFIED",
        "bootstrap": {"schema": "fullmag.docker-accepted-store-bootstrap.v1",
                      "binding": hashlib.sha256(b"fullmag.accepted-store-binding.v1\0" + STORE.encode() + b"/").hexdigest(),
                      "created": True, "store_root": STORE},
        "error": (
            "runtime service ownership was not confirmed: runtime CLI failed: [fullmag] version: "
            "0.1.0-dev.20261209.gaaaaaaaaaaaa+9839 | build: 2026-12-09T11:51:31Z | commit: "
            + COMMIT + " | clean | source snapshot: " + SNAPSHOT +
            "\nError: native service exited during startup (exit status: 1); inspect launcher logs " + LAUNCH
        ),
    }


def phase_log():
    rows = []
    for phase in ("publish_pools", "boot", "initial_sample", "release", "ready"):
        for flag in ("start", "failed" if phase == "ready" else "complete"):
            elapsed = 60025 if flag == "failed" else len(rows) * 5000
            rows.append(json.dumps(dict(schema_version="runtime_startup_phase.v1", component="runtime_service",
                                        event="startup_phase", phase=phase, status=flag,
                                        elapsed_ms=elapsed, remaining_ms=max(0, 60000 - elapsed))))
            if phase == "initial_sample" and flag == "start":
                rows.append('{"event":"compute_node_sample_timing","outcome":"fresh"}')
    rows.append("native runtime service failed: global scheduler startup deadline exceeded before ready")
    return ("\n".join(rows) + "\n").encode()


class SchedulerTimeoutEvidenceTests(unittest.TestCase):
    def test_exact_fresh_and_cold_process(self):
        before = process()
        pins = probe.process_contract(before)
        self.assertEqual(pins["build_commit"], COMMIT)
        self.assertEqual(pins["source_snapshot_sha256"], SNAPSHOT)
        self.assertEqual(pins["launcher_id"], LAUNCH)
        after = dict(before, state="shutdown_unknown", api_exit_code=0,
                     shutdown_error="no pinned runtime service owner was available for authenticated drain")
        self.assertEqual(probe.process_contract(after, stopped=True), pins)

    def test_rejects_prior_service_owner_or_any_shipping_drain(self):
        for change in ({"service_owner": {}}, {"owner_pin": "x"}, {"terminal_service_owner": {}},
                       {"state": "drained"}, {"api_diagnostic_only": False}, {"api_pid": True},
                       {"accepted_store": "/tmp/old"}, {"qualification": "VERIFIED"},
                       {"api_failure_fence": "/tmp/api-failure-x.json"}):
            with self.subTest(change=change), self.assertRaises(BuildControlError):
                probe.process_contract(dict(process(), **change))

    def test_no_other_native_cli_error_is_equivalent(self):
        for old, new in ((" | clean | ", " | dirty | "), ("exit status: 1", "exit status: 2"),
                        (LAUNCH, "../../control"), ("native service exited", "worker exited")):
            data = process()
            data["error"] = data["error"].replace(old, new)
            with self.subTest(old=old), self.assertRaises(BuildControlError):
                probe.process_contract(data)

    def test_expired_discovery_requires_the_original_spawned_pid_and_launcher(self):
        data = process()
        data["error"] = data["error"].split("\nError:")[0] + (
            "\nError: native service PID 91 startup unknown; retained without kill or restart"
            "\n\nCaused by:\n    native service discovery timed out; outcome unknown, restart refused")
        pins = probe.process_contract(data)
        self.assertEqual(pins["discovery_pid"], 91)
        launch = dict(schema_version="runtime_service_launch.v1", launch_id=LAUNCH, state="spawned", pid=91)
        self.assertEqual(probe._failed_launch_id(pins, launch, {"pid": 91}), LAUNCH)
        for override in (dict(pid=90), dict(state="ready"), dict(launch_id="../unbound")):
            with self.subTest(override=override), self.assertRaises(BuildControlError):
                probe._failed_launch_id(pins, {**launch, **override}, {"pid": 91})
        with self.assertRaises(BuildControlError):
            probe._failed_launch_id(pins, launch, {"pid": 92})
        with self.assertRaises(BuildControlError):
            probe.process_contract({**data, "error": data["error"] + " extra"})

    def test_two_fresh_initial_samples_still_require_the_global_ready_deadline(self):
        sample = b'{"event":"compute_node_sample_timing","outcome":"fresh"}\n'
        rows = phase_log().replace(sample, sample + sample)
        probe._validate_launcher(rows, 60)
        with self.assertRaises(BuildControlError):
            probe._validate_launcher(rows.replace(b'"fresh"', b'"missing"', 1), 60)

    def test_clock_expired_in_ready_without_any_ready_success(self):
        probe._validate_launcher(phase_log(), 60)
        for raw in (phase_log().replace(b'"phase": "ready", "status": "failed"',
                                         b'"phase": "ready", "status": "complete"'),
                    phase_log().replace(b'"elapsed_ms": 60025', b'"elapsed_ms": 50000'),
                    phase_log().replace(b"before ready", b"before boot"),
                    phase_log().replace(b'{"event":"compute_node_sample_timing","outcome":"fresh"}\n', b""),
                    phase_log() + b"extra event\n", phase_log() + phase_log()):
            with self.subTest(raw=raw[-100:]), self.assertRaises(BuildControlError):
                probe._validate_launcher(raw, 60)

    def test_open_or_preexisting_scientific_work_cannot_be_quarantined(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            (root / "runs").mkdir()
            (root / "runs" / "accepted-run").mkdir()
            with self.assertRaises(BuildControlError):
                probe._store_snapshot(root, {}, {}, live=False)

    def test_exact_store_proves_released_writer_and_same_two_pool_generations(self):
        config, owner = {}, {}
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            for name in probe.STORE_DIRS:
                (root / name).mkdir(parents=True, exist_ok=True)
            (root / "WRITER.lock").write_text("unchanged")
            writer = root / "WRITER.owner.json"
            writer.write_text(json.dumps({"schema": "fullmag.writer.v1", "released": True}))
            for role, (schema, suffix) in probe.ROLE_CONTRACT.items():
                pool_id = "docker-all." + role
                owner[role + "_pool_id"] = config[role + "_pool_id"] = pool_id
                owner[role + "_pool_generation"] = 1
                config[role + "_resources"] = [{"resource_id": pool_id + ".cpu"}]
                record = {"schema_version": schema, "pool_id": pool_id, "generation": 1,
                          "resources": config[role + "_resources"]}
                (root / "scheduler_pools" / (pool_id + "." + suffix)).write_text(json.dumps(record))
            summary = probe._store_snapshot(root, config, owner, live=False)
            self.assertEqual(len(summary["files"]), 4)
            changed = copy.deepcopy(owner)
            changed["compute_pool_generation"] = 2
            with self.assertRaisesRegex(BuildControlError, "scheduler pool"):
                probe._store_snapshot(root, config, changed, live=False)
            wrong = copy.deepcopy(config)
            wrong["preparation_resources"] = []
            with self.assertRaisesRegex(BuildControlError, "scheduler pool"):
                probe._store_snapshot(root, wrong, owner, live=False)
            writer.write_text(json.dumps({"schema": "fullmag.writer.v1", "released": False}))
            with self.assertRaisesRegex(BuildControlError, "released"):
                probe._store_snapshot(root, config, owner, live=False)

    def test_ledger_requires_zero_reservations_and_released_writer(self):
        cfg = {"host_execution": {"schema_version": "runtime_service_host_execution.v1",
                                 "ledger_root": "/host-ledger/ledger", "policy": {"host_id": "ours"}}}
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            file = root / "HOST_RESOURCE_LEDGER.json"
            ledger = {"schema_version": "host_resource_ledger.v4", "policy": {"host_id": "ours"}, "reservations": []}
            file.write_text(json.dumps(ledger))
            writer = root / "WRITER.owner.json"
            writer.write_text(json.dumps({"schema": "fullmag.writer.v1", "released": True}))
            (root / "HOST_INVENTORY_OWNER.json").write_text(json.dumps({"schema_version": "host_inventory_owner.v1"}))
            self.assertEqual(probe._ledger_snapshot(root, cfg)["reservation_count"], 0)
            for bad in (dict(ledger, policy={"host_id": "theirs"}), dict(ledger, reservations=[{"state": "active"}])):
                file.write_text(json.dumps(bad))
                with self.assertRaises(BuildControlError):
                    probe._ledger_snapshot(root, cfg)
            file.write_text(json.dumps(ledger))
            writer.write_text(json.dumps({"schema": "fullmag.writer.v1", "released": False}))
            with self.assertRaises(BuildControlError):
                probe._ledger_snapshot(root, cfg)

    def test_incomplete_ledger_directory_cannot_be_archived(self):
        cfg = {"host_execution": {"schema_version": "runtime_service_host_execution.v1",
                                  "ledger_root": "/host-ledger/ledger", "policy": {"host_id": "ours"}}}
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            private = root / "runtime-state" / "cas"
            private.mkdir(parents=True)
            (private / "only-copy.json").write_text("{}")
            for name, record in {
                "HOST_RESOURCE_LEDGER.json": {"schema_version": "host_resource_ledger.v4",
                                              "policy": {"host_id": "ours"}, "reservations": []},
                "WRITER.owner.json": {"schema": "fullmag.writer.v1", "released": True},
                "HOST_INVENTORY_OWNER.json": {"schema_version": "host_inventory_owner.v1"},
            }.items():
                (root / name).write_text(json.dumps(record))
            scan = os.scandir
            def inaccessible(path):
                if Path(path) == private:
                    raise PermissionError(13, "fixture directory became inaccessible", str(path))
                return scan(path)
            with mock.patch.object(os, "scandir", side_effect=inaccessible):
                with self.assertRaisesRegex(BuildControlError, "ledger directory"):
                    probe._ledger_snapshot(root, cfg)
            self.assertEqual(probe._ledger_snapshot(root, cfg)["directories"], ["runtime-state", "runtime-state/cas"])

    def test_shutdown_transition_requires_all_history_and_same_image(self):
        initial = process()
        before = {"schema": probe.SCHEMA, "process": initial, "process_sha256": "a" * 64, "stopped": False,
                  "runtime_status": {"state": "failed", "reason": "owner_failed"}, "image_id": IMAGE,
                  "store": {"files": {"WRITER.lock": "5" * 64}}, "ledger": {"reservation_count": 0},
                  "owner_sha256": "c" * 64, "fence_sha256": "d" * 64, "backend_id": "e" * 64}
        cold = dict(initial, state="shutdown_unknown", api_exit_code=0, shutdown_error=probe.SHUTDOWN)
        after = dict(before, process=cold, process_sha256="b" * 64, stopped=True, runtime_status=None)
        probe.validate_transition(before, after, IMAGE)
        for key in ("owner_sha256", "fence_sha256", "store", "image_id", "backend_id", "ledger"):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                probe.validate_transition(before, dict(after, **{key: "changed"}), IMAGE)
        with self.assertRaises(BuildControlError):
            probe.validate_transition(before, dict(after, process=dict(cold, shutdown_error="owner drained")), IMAGE)

    def test_exact_linux_binding_is_required(self):
        receipt = process()
        receipt["bootstrap"]["binding"] = hashlib.sha256(STORE.encode()).hexdigest()
        with self.assertRaisesRegex(BuildControlError, "freshly bootstrapped"):
            probe.process_contract(receipt)

    def test_private_ledger_must_match_root_and_subpath(self):
        volume = "fullmag-build-control-test"
        def row(target, subpath):
            return {"Type": "volume", "Source": volume, "Target": target, "ReadOnly": False,
                    "VolumeOptions": {"NoCopy": True, "Subpath": subpath}}
        data = {"HostConfig": {"Mounts": [row("/opt/fullmag/control", ""), row("/host-ledger", "private/ledger")]},
                "Mounts": [{"Type": "volume", "Name": volume, "Destination": t, "RW": True}
                          for t in ("/opt/fullmag/control", "/host-ledger")]}
        probe._private_mounts(data, volume)
        for target, key, value in ((1, "Source", "fullmag-other"), (1, "VolumeOptions", {}),
                                   (0, "VolumeOptions", {"NoCopy": True, "Subpath": "fake"})):
            bad = copy.deepcopy(data)
            bad["HostConfig"]["Mounts"][target][key] = value
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                probe._private_mounts(bad, volume)


if __name__ == "__main__":
    unittest.main()
